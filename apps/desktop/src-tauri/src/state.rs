use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_core::Document;
use serde::Serialize;

use crate::commands::settings::same_path;
use crate::lsp;
use crate::terminal::TerminalManager;

/// A raster image opened read-only. The file is never decoded
/// as text and never journaled; its bytes are read on demand
/// for the viewer, so opening one costs no copy in Rust.
pub struct ImageDocument {
    pub path: PathBuf,
    pub mime: &'static str,
    pub bytes: u64,
}

/// One open document and, while it is untitled, its display name.
/// For an image, `document` is an unused untitled placeholder and
/// `image` carries the real identity; every text command refuses
/// image documents through `ensure_text`.
pub struct OpenDocument {
    pub document: Document,
    pub image: Option<ImageDocument>,
    pub untitled_name: Option<String>,
    /// Cached line filter: query plus matching line numbers.
    /// Kept in Rust so a broad filter over millions of lines
    /// never crosses IPC as one array; rows fetch by window.
    pub filter: Option<(String, Vec<u32>)>,
}

impl OpenDocument {
    pub fn path(&self) -> Option<&Path> {
        self.image
            .as_ref()
            .map(|image| image.path.as_path())
            .or_else(|| self.document.path())
    }

    pub fn name(&self) -> String {
        self.path().map_or_else(
            || {
                self.untitled_name
                    .clone()
                    .unwrap_or_else(|| "Untitled".to_owned())
            },
            |path| {
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                )
            },
        )
    }
}

/// Every open document, in tab order, keyed by a stable id.
#[derive(Default)]
pub struct Documents {
    pub by_id: BTreeMap<u64, OpenDocument>,
    pub order: Vec<u64>,
    pub next_id: u64,
    pub untitled_counter: u64,
}

impl Documents {
    pub fn insert(&mut self, document: Document, untitled_name: Option<String>) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.by_id.insert(
            id,
            OpenDocument {
                document,
                image: None,
                untitled_name,
                filter: None,
            },
        );
        self.order.push(id);
        id
    }

    pub fn insert_image(&mut self, image: ImageDocument) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.by_id.insert(
            id,
            OpenDocument {
                document: Document::untitled(),
                image: Some(image),
                untitled_name: None,
                filter: None,
            },
        );
        self.order.push(id);
        id
    }

    /// Id of the open document bound to `path`, if any. Two
    /// documents must never share a path: they would share a
    /// journal and corrupt each other's recovery.
    pub fn id_for_path(&self, path: &Path) -> Option<u64> {
        self.order.iter().copied().find(|id| {
            self.by_id
                .get(id)
                .and_then(|open| open.path())
                .is_some_and(|open_path| same_path(open_path, path))
        })
    }

    pub fn get_mut(&mut self, id: u64) -> Result<&mut OpenDocument, String> {
        self.by_id
            .get_mut(&id)
            .ok_or_else(|| format!("document {id} is not open"))
    }
}

/// Editor state shared by commands. Every field is a
/// shared handle, so cloning the state is cheap and a
/// command can move its clone into `spawn_blocking`
/// instead of blocking the command thread on a language
/// server, a database, or a plugin.
#[derive(Clone, Default)]
pub struct EditorState {
    pub documents: Arc<Mutex<Documents>>,
    pub lsp: Arc<lsp::LspManager>,
    pub terminals: TerminalManager,
}

/// Document statistics returned to the frontend.
#[derive(Serialize)]
#[allow(clippy::struct_excessive_bools)] // Serialized DTO, not state machine.
pub struct Stats {
    pub id: u64,
    pub kind: String,
    pub image_mime: Option<String>,
    pub name: String,
    pub path: Option<String>,
    pub bytes: usize,
    pub lines: usize,
    pub dirty: bool,
    pub journaled: bool,
    pub recovered_transactions: usize,
    pub torn_tail: bool,
    pub recovery_conflict: bool,
    pub exists: bool,
    pub undo_depth: usize,
    pub redo_depth: usize,
    pub encoding: String,
    pub detection: String,
    pub decode_errors: bool,
    pub line_ending: String,
}

/// Tab-strip summary of one open document.
#[derive(Serialize)]
pub struct DocumentSummary {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub path: Option<String>,
    pub dirty: bool,
}

pub fn stats(id: u64, open: &mut OpenDocument) -> Stats {
    let name = open.name();
    if let Some(image) = &open.image {
        return Stats {
            id,
            kind: "image".to_owned(),
            image_mime: Some(image.mime.to_owned()),
            name,
            path: Some(image.path.display().to_string()),
            bytes: usize::try_from(image.bytes).unwrap_or(usize::MAX),
            lines: 0,
            dirty: false,
            journaled: false,
            recovered_transactions: 0,
            torn_tail: false,
            recovery_conflict: false,
            exists: image.path.exists(),
            undo_depth: 0,
            redo_depth: 0,
            encoding: String::new(),
            detection: String::new(),
            decode_errors: false,
            line_ending: String::new(),
        };
    }
    let document = &mut open.document;
    Stats {
        id,
        kind: "text".to_owned(),
        image_mime: None,
        name,
        path: document.path().map(|path| path.display().to_string()),
        bytes: document.len(),
        lines: document.table().line_count(),
        dirty: document.is_dirty(),
        journaled: document.has_journaled_edits(),
        recovered_transactions: document.recovery().transactions,
        torn_tail: document.recovery().torn_tail,
        recovery_conflict: document.recovery().conflict,
        exists: document.exists_on_disk(),
        undo_depth: document.table().undo_depth(),
        redo_depth: document.table().redo_depth(),
        encoding: document.encoding().label().to_owned(),
        detection: document.detection_label(),
        decode_errors: document.had_decode_errors(),
        line_ending: document.line_ending().label().to_owned(),
    }
}

pub fn summaries(documents: &Documents) -> Vec<DocumentSummary> {
    documents
        .order
        .iter()
        .filter_map(|id| {
            documents.by_id.get(id).map(|open| DocumentSummary {
                id: *id,
                kind: if open.image.is_some() {
                    "image".to_owned()
                } else {
                    "text".to_owned()
                },
                name: open.name(),
                path: open.path().map(|path| path.display().to_string()),
                dirty: open.image.is_none() && open.document.is_dirty(),
            })
        })
        .collect()
}

pub fn lock(state: &EditorState) -> Result<std::sync::MutexGuard<'_, Documents>, String> {
    state
        .documents
        .lock()
        .map_err(|_| "editor state lock poisoned".to_owned())
}

pub fn with_document<T>(
    state: &EditorState,
    id: u64,
    action: impl FnOnce(&mut OpenDocument) -> Result<T, String>,
) -> Result<T, String> {
    let mut documents = lock(state)?;
    let result = action(documents.get_mut(id)?);
    drop(documents);
    result
}

/// Refuses a text operation on an image document. The UI
/// disables those commands for images; this is the backstop so
/// no path can edit the placeholder document behind an image.
pub fn ensure_text(open: &OpenDocument) -> Result<(), String> {
    if open.image.is_some() {
        return Err(format!("{} is an image and cannot be edited", open.name()));
    }
    Ok(())
}

/// MIME type for a raster image path the webview can decode,
/// or `None` for a text document. Mirrors the frontend list in
/// `packages/editor-core/src/image.ts`; SVG stays text because
/// it is editable XML, and TIFF/HEIC stay text because the
/// webview cannot decode them.
pub fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" | "apng" => Some("image/png"),
        "jpg" | "jpeg" | "jfif" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}

/// Largest image handed to the webview as a data URL.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Snapshot of a document for the language server, or `None`
/// while it is untitled (no path, no language).
pub fn lsp_snapshot(state: &EditorState, id: u64) -> Option<lsp::Snapshot> {
    let mut documents = lock(state).ok()?;
    let snapshot = documents.by_id.get_mut(&id).and_then(|open| {
        if open.image.is_some() {
            return None;
        }
        let path = open.document.path()?.to_path_buf();
        let text = open.document.table().text().ok()?;
        Some(lsp::Snapshot { path, text })
    });
    drop(documents);
    snapshot
}

/// Syncs a document to its language server off the command
/// thread: first spawn plus initialize can take seconds, and an
/// edit must never wait on it. Failures surface through
/// `lsp_status`, not as edit errors.
pub fn lsp_sync_async(state: &EditorState, id: u64) {
    if let Some(snapshot) = lsp_snapshot(state, id) {
        let manager = Arc::clone(&state.lsp);
        std::thread::spawn(move || {
            let _ = manager.sync(&snapshot);
        });
    }
}

/// Byte offset of (line, character column), clamped to the line.
pub fn offset_of(document: &mut Document, line: usize, column: usize) -> Result<usize, String> {
    let range = document
        .table()
        .line_range(line)
        .ok_or_else(|| format!("line {line} is outside the document"))?;
    let text = document
        .table()
        .text_range(range.clone())
        .map_err(|error| error.to_string())?;
    let within = text
        .char_indices()
        .nth(column)
        .map_or(text.len(), |(index, _)| index);
    Ok(range.start + within)
}
