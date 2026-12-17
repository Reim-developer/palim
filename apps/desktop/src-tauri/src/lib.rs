#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Palim desktop shell: Tauri commands over `palim-core`.
//!
//! The frontend renders a virtualized window of lines and sends edits
//! as (line, column) operations against a document id; every open
//! document, its journal, and its undo history live here in Rust, so
//! the GUI never holds a whole file. Opening a path that is already
//! open activates the existing document instead of opening a second
//! copy, which would fight over the same journal.

mod lsp;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use palim_core::{Document, LineEnding, SettingsFile, SettingsScope, TailPoll, TextEncoding};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

/// A raster image opened read-only. The file is never decoded
/// as text and never journaled; its bytes are read on demand
/// for the viewer, so opening one costs no copy in Rust.
struct ImageDocument {
    path: PathBuf,
    mime: &'static str,
    bytes: u64,
}

/// One open document and, while it is untitled, its display name.
/// For an image, `document` is an unused untitled placeholder and
/// `image` carries the real identity; every text command refuses
/// image documents through `ensure_text`.
struct OpenDocument {
    document: Document,
    image: Option<ImageDocument>,
    untitled_name: Option<String>,
    /// Cached line filter: query plus matching line numbers.
    /// Kept in Rust so a broad filter over millions of lines
    /// never crosses IPC as one array; rows fetch by window.
    filter: Option<(String, Vec<u32>)>,
}

impl OpenDocument {
    fn path(&self) -> Option<&Path> {
        self.image
            .as_ref()
            .map(|image| image.path.as_path())
            .or_else(|| self.document.path())
    }

    fn name(&self) -> String {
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
struct Documents {
    by_id: BTreeMap<u64, OpenDocument>,
    order: Vec<u64>,
    next_id: u64,
    untitled_counter: u64,
}

impl Documents {
    fn insert(&mut self, document: Document, untitled_name: Option<String>) -> u64 {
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

    fn insert_image(&mut self, image: ImageDocument) -> u64 {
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
    fn id_for_path(&self, path: &Path) -> Option<u64> {
        self.order.iter().copied().find(|id| {
            self.by_id
                .get(id)
                .and_then(|open| open.path())
                .is_some_and(|open_path| same_path(open_path, path))
        })
    }

    fn get_mut(&mut self, id: u64) -> Result<&mut OpenDocument, String> {
        self.by_id
            .get_mut(&id)
            .ok_or_else(|| format!("document {id} is not open"))
    }
}

/// Editor state shared by commands.
#[derive(Default)]
pub struct EditorState {
    documents: Mutex<Documents>,
    lsp: std::sync::Arc<lsp::LspManager>,
}

/// Document statistics returned to the frontend.
#[derive(Serialize)]
#[allow(clippy::struct_excessive_bools)] // Serialized DTO, not state machine.
pub struct Stats {
    id: u64,
    kind: String,
    image_mime: Option<String>,
    name: String,
    path: Option<String>,
    bytes: usize,
    lines: usize,
    dirty: bool,
    journaled: bool,
    recovered_transactions: usize,
    torn_tail: bool,
    recovery_conflict: bool,
    exists: bool,
    undo_depth: usize,
    redo_depth: usize,
    encoding: String,
    detection: String,
    decode_errors: bool,
    line_ending: String,
}

/// Tab-strip summary of one open document.
#[derive(Serialize)]
pub struct DocumentSummary {
    id: u64,
    kind: String,
    name: String,
    path: Option<String>,
    dirty: bool,
}

fn stats(id: u64, open: &mut OpenDocument) -> Stats {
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

fn summaries(documents: &Documents) -> Vec<DocumentSummary> {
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

fn lock<'a>(
    state: &'a State<'_, EditorState>,
) -> Result<std::sync::MutexGuard<'a, Documents>, String> {
    state
        .documents
        .lock()
        .map_err(|_| "editor state lock poisoned".to_owned())
}

fn with_document<T>(
    state: &State<'_, EditorState>,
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
fn ensure_text(open: &OpenDocument) -> Result<(), String> {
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
fn image_mime_for_path(path: &Path) -> Option<&'static str> {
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
const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Snapshot of a document for the language server, or `None`
/// while it is untitled (no path, no language).
fn lsp_snapshot(state: &State<'_, EditorState>, id: u64) -> Option<lsp::Snapshot> {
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
fn lsp_sync_async(state: &State<'_, EditorState>, id: u64) {
    if let Some(snapshot) = lsp_snapshot(state, id) {
        let manager = std::sync::Arc::clone(&state.lsp);
        std::thread::spawn(move || {
            let _ = manager.sync(&snapshot);
        });
    }
}

/// Byte offset of (line, character column), clamped to the line.
fn offset_of(document: &mut Document, line: usize, column: usize) -> Result<usize, String> {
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

/// Opens `path`, or activates the document already bound to it.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn open_document(state: State<'_, EditorState>, path: &str) -> Result<Stats, String> {
    let path = Path::new(path);
    let mut documents = lock(&state)?;
    if let Some(id) = documents.id_for_path(path) {
        let result = stats(id, documents.get_mut(id)?);
        drop(documents);
        lsp_sync_async(&state, id);
        return Ok(result);
    }
    if let Some(mime) = image_mime_for_path(path) {
        let metadata =
            std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
        if !metadata.is_file() {
            return Err(format!("{} is not a file", path.display()));
        }
        let id = documents.insert_image(ImageDocument {
            path: path.to_path_buf(),
            mime,
            bytes: metadata.len(),
        });
        return Ok(stats(id, documents.get_mut(id)?));
    }
    let document = Document::open(path).map_err(|error| error.to_string())?;
    let id = documents.insert(document, None);
    let result = stats(id, documents.get_mut(id)?);
    drop(documents);
    lsp_sync_async(&state, id);
    Ok(result)
}

/// Creates a new untitled document.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn new_document(state: State<'_, EditorState>) -> Result<Stats, String> {
    let mut documents = lock(&state)?;
    documents.untitled_counter += 1;
    let name = format!("Untitled-{}", documents.untitled_counter);
    let id = documents.insert(Document::untitled(), Some(name));
    Ok(stats(id, documents.get_mut(id)?))
}

/// Returns statistics for an already open document (tab switch).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn activate_document(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    with_document(&state, id, |open| Ok(stats(id, open)))
}

/// Every open document in tab order.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn list_documents(state: State<'_, EditorState>) -> Result<Vec<DocumentSummary>, String> {
    let documents = lock(&state)?;
    Ok(summaries(&documents))
}

/// Closes a document. With `discard`, its journal is checkpointed
/// first so reopening the file does not recover edits the user
/// explicitly chose not to save; without it, a dirty document's
/// journal stays on disk and recovery still offers the edits.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn close_document(
    state: State<'_, EditorState>,
    id: u64,
    discard: bool,
) -> Result<Vec<DocumentSummary>, String> {
    let mut documents = lock(&state)?;
    if discard && documents.get_mut(id)?.image.is_none() {
        documents
            .get_mut(id)?
            .document
            .discard_journal()
            .map_err(|error| error.to_string())?;
    }
    let closed_path = documents
        .by_id
        .get(&id)
        .and_then(|open| open.path().map(Path::to_path_buf));
    documents.by_id.remove(&id);
    documents.order.retain(|open_id| *open_id != id);
    let result = summaries(&documents);
    drop(documents);
    if let Some(path) = closed_path {
        state.lsp.closed(&path);
    }
    Ok(result)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn get_lines(
    state: State<'_, EditorState>,
    id: u64,
    start: usize,
    count: usize,
) -> Result<Vec<String>, String> {
    with_document(&state, id, |open| {
        if open.image.is_some() {
            return Ok(Vec::new());
        }
        open.document
            .table()
            .lines_text(start, count)
            .map_err(|error| error.to_string())
    })
}

/// Image bytes for the viewer, as a data URL.
#[derive(Serialize)]
pub struct ImageDataDto {
    mime: String,
    data_url: String,
    bytes: usize,
}

/// Reads an image document's bytes and returns them as a data
/// URL the webview renders without network or filesystem
/// access. Refused past the size cap: the viewer reports the
/// size instead of holding the file plus its base64 form.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn get_image_data(state: State<'_, EditorState>, id: u64) -> Result<ImageDataDto, String> {
    let (path, mime) = {
        let documents = lock(&state)?;
        let open = documents
            .by_id
            .get(&id)
            .ok_or_else(|| format!("document {id} is not open"))?;
        let image = open
            .image
            .as_ref()
            .ok_or_else(|| format!("{} is not an image document", open.name()))?;
        let found = (image.path.clone(), image.mime);
        drop(documents);
        found
    };
    let metadata =
        std::fs::metadata(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.len() > MAX_IMAGE_BYTES {
        let tenths = metadata.len() * 10 / 1024 / 1024;
        return Err(format!(
            "{} is {}.{} MiB; images over {} MiB are not previewed",
            path.display(),
            tenths / 10,
            tenths % 10,
            MAX_IMAGE_BYTES / 1024 / 1024
        ));
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(ImageDataDto {
        mime: mime.to_owned(),
        data_url: format!(
            "data:{mime};base64,{}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes)
        ),
        bytes: bytes.len(),
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn insert_text(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
    text: &str,
) -> Result<Stats, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        let offset = offset_of(&mut open.document, line, column)?;
        open.filter = None;
        open.document
            .insert(offset, text)
            .map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn delete_range(
    state: State<'_, EditorState>,
    id: u64,
    start_line: usize,
    start_column: usize,
    end_line: usize,
    end_column: usize,
) -> Result<Stats, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        let start = offset_of(&mut open.document, start_line, start_column)?;
        let end = offset_of(&mut open.document, end_line, end_column)?;
        open.filter = None;
        open.document
            .delete(start..end)
            .map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn undo(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        open.filter = None;
        open.document.undo().map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn redo(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        open.filter = None;
        open.document.redo().map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn save(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        open.document.save().map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    });
    if let Ok(saved) = &result {
        lsp_sync_async(&state, id);
        if let Some(path) = &saved.path {
            state.lsp.saved(Path::new(path));
        }
    }
    result
}

/// Saves a document under a new path and binds it there. Refused
/// when another open document already owns the target path.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn save_as(state: State<'_, EditorState>, id: u64, path: &str) -> Result<Stats, String> {
    let path = Path::new(path);
    let mut documents = lock(&state)?;
    if let Some(owner) = documents.id_for_path(path) {
        if owner != id {
            return Err(format!("{} is already open in another tab", path.display()));
        }
    }
    let open = documents.get_mut(id)?;
    ensure_text(open)?;
    open.document
        .save_as(path)
        .map_err(|error| error.to_string())?;
    open.untitled_name = None;
    let result = stats(id, open);
    drop(documents);
    lsp_sync_async(&state, id);
    Ok(result)
}

/// One search match, located for the frontend result list.
#[derive(Serialize)]
pub struct FindMatch {
    line: usize,
    column: usize,
    offset: usize,
}

/// Matches returned per search; the panel reports truncation.
const FIND_LIMIT: usize = 1000;

/// Capped matches plus the true total.
#[derive(Serialize)]
pub struct FindResult {
    matches: Vec<FindMatch>,
    total: usize,
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn find(state: State<'_, EditorState>, id: u64, query: &str) -> Result<FindResult, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        let document = &mut open.document;
        let offsets = document.table().find_all(query);
        let total = offsets.len();
        let mut matches = Vec::new();
        for offset in offsets.into_iter().take(FIND_LIMIT) {
            let low = document.table().line_at_offset(offset);
            let line_start = document.table().line_start(low).unwrap_or(0);
            let column = document
                .table()
                .text_range(line_start..offset)
                .map_or(0, |text| text.chars().count());
            matches.push(FindMatch {
                line: low,
                column,
                offset,
            });
        }
        Ok(FindResult { matches, total })
    })
}

/// Changes the document encoding. Mode `convert` keeps the text
/// and re-encodes on save; mode `reopen` re-reads the file bytes
/// under the new encoding, discarding unsaved edits.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn set_encoding(
    state: State<'_, EditorState>,
    id: u64,
    encoding: &str,
    mode: &str,
) -> Result<Stats, String> {
    let encoding =
        TextEncoding::from_label(encoding).ok_or_else(|| format!("unknown encoding {encoding}"))?;
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        match mode {
            "convert" => open.document.set_encoding(encoding),
            "reopen" => open
                .document
                .reopen_with_encoding(encoding)
                .map_err(|error| error.to_string())?,
            other => return Err(format!("unknown encoding mode {other}")),
        }
        Ok(stats(id, open))
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

/// Converts line endings on the next save.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn set_line_ending(
    state: State<'_, EditorState>,
    id: u64,
    line_ending: &str,
) -> Result<Stats, String> {
    let line_ending = LineEnding::from_label(line_ending)
        .ok_or_else(|| format!("unknown line ending {line_ending}"))?;
    with_document(&state, id, |open| {
        ensure_text(open)?;
        open.document.set_line_ending(line_ending);
        Ok(stats(id, open))
    })
}

/// Replace-all outcome: new statistics plus the replacement count.
#[derive(Serialize)]
pub struct ReplaceResult {
    stats: Stats,
    replaced: usize,
}

/// Replaces every occurrence of `query` as one undo step.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn replace_all(
    state: State<'_, EditorState>,
    id: u64,
    query: &str,
    replacement: &str,
) -> Result<ReplaceResult, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        open.filter = None;
        let replaced = open
            .document
            .replace_all(query, replacement)
            .map_err(|error| error.to_string())?;
        Ok(ReplaceResult {
            stats: stats(id, open),
            replaced,
        })
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

/// Filter outcome: matching-line count.
#[derive(Serialize)]
pub struct FilterResult {
    total: usize,
}

/// One filtered row: original line number plus its text.
#[derive(Serialize)]
pub struct FilteredLine {
    line: usize,
    text: String,
}

/// Caches a line filter for a document, or clears it with a null
/// or empty query. The matching index stays in Rust.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn set_filter(
    state: State<'_, EditorState>,
    id: u64,
    query: Option<String>,
) -> Result<FilterResult, String> {
    with_document(&state, id, |open| {
        match query.filter(|query| !query.is_empty()) {
            None => {
                open.filter = None;
                Ok(FilterResult {
                    total: if open.image.is_some() {
                        0
                    } else {
                        open.document.table().line_count()
                    },
                })
            }
            Some(query) => {
                ensure_text(open)?;
                let lines = open.document.table().matching_lines(&query);
                let total = lines.len();
                open.filter = Some((query, lines));
                Ok(FilterResult { total })
            }
        }
    })
}

/// Filtered rows `[start_row, start_row + count)` for the
/// virtual-scroll window.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn get_filtered_lines(
    state: State<'_, EditorState>,
    id: u64,
    start_row: usize,
    count: usize,
) -> Result<Vec<FilteredLine>, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        let Some((_, lines)) = &open.filter else {
            return Ok(Vec::new());
        };
        let wanted: Vec<usize> = lines
            .iter()
            .skip(start_row)
            .take(count)
            .map(|line| *line as usize)
            .collect();
        let mut rows = Vec::with_capacity(wanted.len());
        for line in wanted {
            rows.push(FilteredLine {
                line,
                text: open
                    .document
                    .table()
                    .line_text(line)
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default(),
            });
        }
        Ok(rows)
    })
}

/// Filter row of an original line, or null when filtered out.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn row_of_line(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
) -> Result<Option<usize>, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        Ok(match &open.filter {
            None => Some(line),
            Some((_, lines)) => u32::try_from(line)
                .ok()
                .and_then(|line| lines.binary_search(&line).ok()),
        })
    })
}

/// Tail-follow poll outcome for the frontend.
#[derive(Serialize)]
pub struct TailPollDto {
    outcome: String,
    stats: Stats,
    appended_lines: usize,
    filter_total: Option<usize>,
}

/// Folds externally appended bytes into the document and extends
/// an active filter over just the new lines.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn poll_tail(state: State<'_, EditorState>, id: u64) -> Result<TailPollDto, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        let old_lines = open.document.table().line_count();
        let poll = open
            .document
            .poll_external_append()
            .map_err(|error| error.to_string())?;
        let (outcome, appended_lines) = match poll {
            TailPoll::Unchanged => ("unchanged", 0),
            TailPoll::Changed => ("changed", 0),
            TailPoll::Appended { lines, .. } => {
                if let Some((query, matched)) = &mut open.filter {
                    /* The previously last line may have been
                     * completed by the append; recheck from it.
                     * Drop a stale entry for it first. */
                    let from = old_lines.saturating_sub(1);
                    while matched.last().is_some_and(|line| *line as usize >= from) {
                        matched.pop();
                    }
                    let total = open.document.table().line_count();
                    let texts = open
                        .document
                        .table()
                        .lines_text(from, total - from)
                        .map_err(|error| error.to_string())?;
                    for (index, text) in texts.iter().enumerate() {
                        if text.contains(query.as_str()) {
                            matched.push(u32::try_from(from + index).unwrap_or(u32::MAX));
                        }
                    }
                }
                ("appended", lines)
            }
        };
        Ok(TailPollDto {
            outcome: outcome.to_owned(),
            appended_lines,
            filter_total: open.filter.as_ref().map(|(_, lines)| lines.len()),
            stats: stats(id, open),
        })
    })
}

/// Native open-file dialog. Returns the chosen path, or `None`
/// when the user cancels. The callback form keeps the dialog off
/// the command thread; the result is awaited on a blocking task.
#[tauri::command]
async fn pick_open_file(app: AppHandle) -> Result<Option<String>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.dialog().file().pick_file(move |path| {
        let _ = sender.send(path);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || receiver.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "file dialog closed without a result".to_owned())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.display().to_string()))
}

/// Native save-file dialog with a suggested file name.
#[tauri::command]
async fn pick_save_file(app: AppHandle, default_name: &str) -> Result<Option<String>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_file_name(default_name)
        .save_file(move |path| {
            let _ = sender.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || receiver.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "file dialog closed without a result".to_owned())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.display().to_string()))
}

/// One entry in a directory listing.
#[derive(Serialize)]
pub struct DirectoryEntryDto {
    name: String,
    path: String,
    is_directory: bool,
    is_symlink: bool,
}

/// One directory level for the file tree. Directories expand
/// lazily: listing never walks children, and a level past the cap
/// reports `truncated` instead of silently omitting entries.
#[derive(Serialize)]
pub struct DirectoryListingDto {
    path: String,
    name: String,
    entries: Vec<DirectoryEntryDto>,
    truncated: bool,
}

/// Entries returned per directory level.
const DIRECTORY_LIMIT: usize = 2000;

fn list_directory_at(path: &Path, limit: usize) -> Result<DirectoryListingDto, String> {
    if !path.is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    let mut entries = Vec::new();
    let mut skipped = false;
    for entry in std::fs::read_dir(path).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let entry_path = entry.path();
        let name = entry.file_name();
        /* Journal artifacts are Palim's own state, not user
         * files; non-UTF-8 names cannot be addressed honestly
         * through the string path contract, so they are omitted
         * and the listing reports itself truncated. */
        if name.to_string_lossy().ends_with(".palim-journal") {
            continue;
        }
        let Some(name) = name.to_str().map(str::to_owned) else {
            skipped = true;
            continue;
        };
        let is_symlink = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        entries.push(DirectoryEntryDto {
            name,
            is_directory: entry_path.is_dir(),
            is_symlink,
            path: entry_path.display().to_string(),
        });
    }
    entries.sort_by(|left, right| {
        right
            .is_directory
            .cmp(&left.is_directory)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
            .then_with(|| left.name.cmp(&right.name))
    });
    let truncated = skipped || entries.len() > limit;
    entries.truncate(limit);
    Ok(DirectoryListingDto {
        name: path.file_name().map_or_else(
            || path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        path: path.display().to_string(),
        entries,
        truncated,
    })
}

/// Lists one directory level for file-tree expansion.
#[tauri::command]
fn list_directory(path: &str) -> Result<DirectoryListingDto, String> {
    list_directory_at(Path::new(path), DIRECTORY_LIMIT)
}

/// Native open-directory dialog. Returns the chosen path, or
/// `None` when the user cancels.
#[tauri::command]
async fn pick_open_directory(app: AppHandle) -> Result<Option<String>, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    app.dialog().file().pick_folder(move |path| {
        let _ = sender.send(path);
    });
    let picked = tauri::async_runtime::spawn_blocking(move || receiver.recv())
        .await
        .map_err(|error| error.to_string())?
        .map_err(|_| "directory dialog closed without a result".to_owned())?;
    Ok(picked
        .and_then(|path| path.into_path().ok())
        .map(|path| path.display().to_string()))
}

/* ---- Files panel operations ----
 * Create, rename, move, copy, trash, reveal, and tab reorder.
 * Recursive copy/move goes through fs_extra, filesystem errors
 * through fs_err, deletion through the trash crate (never a
 * permanent delete), and reveal through tauri-plugin-opener.
 * Open documents under a moved path follow it, journal included,
 * so unsaved edits stay recoverable under the new name. */

fn validate_entry_name(name: &str, allow_segments: bool) -> Result<Vec<String>, String> {
    let segments: Vec<String> = name
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    if segments.is_empty()
        || segments
            .iter()
            .any(|segment| segment == "." || segment == "..")
        || (!allow_segments && segments.len() != 1)
    {
        return Err(format!("\"{name}\" is not a valid file name"));
    }
    Ok(segments)
}

fn journal_beside(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".palim-journal");
    path.with_file_name(name)
}

fn unique_copy_target(target: &Path) -> PathBuf {
    if !target.exists() {
        return target.to_path_buf();
    }
    let parent = target.parent().unwrap_or_else(|| Path::new(""));
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name.as_ref(), ""),
    };
    for n in 1.. {
        let suffix = if n == 1 {
            " copy".to_owned()
        } else {
            format!(" copy {n}")
        };
        let candidate = parent.join(format!("{stem}{suffix}{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

fn remove_journals_under(root: &Path) {
    let Ok(entries) = fs_err::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_journals_under(&path);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with(".palim-journal"))
        {
            let _ = fs_err::remove_file(&path);
        }
    }
}

fn copy_entry(source: &Path, target: &Path) -> Result<(), String> {
    if source.is_dir() {
        fs_err::create_dir_all(target).map_err(|error| error.to_string())?;
        let options = fs_extra::dir::CopyOptions::new().content_only(true);
        fs_extra::dir::copy(source, target, &options).map_err(|error| error.to_string())?;
        /* Journals are recovery state, not content: a copy
         * starts clean. */
        remove_journals_under(target);
    } else {
        fs_err::copy(source, target).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn move_entry(source: &Path, target: &Path) -> Result<(), String> {
    if fs_err::rename(source, target).is_ok() {
        return Ok(());
    }
    /* Cross-device or locked: copy, then remove. */
    copy_entry(source, target)?;
    fs_extra::remove_items(&[source]).map_err(|error| error.to_string())
}

/// Rebinds every open document under `source` to its path under
/// `target`, closing the old LSP documents and opening the new.
fn rebind_open_documents(
    state: &State<'_, EditorState>,
    source: &Path,
    target: &Path,
) -> Result<(), String> {
    let mut snapshots = Vec::new();
    {
        let mut documents = lock(state)?;
        for open in documents.by_id.values_mut() {
            let Some(old) = open.path().map(Path::to_path_buf) else {
                continue;
            };
            let Ok(rest) = old.strip_prefix(source) else {
                continue;
            };
            let new = target.join(rest);
            state.lsp.closed(&old);
            if let Some(image) = &mut open.image {
                image.path.clone_from(&new);
            } else {
                open.document
                    .rebind_path(&new)
                    .map_err(|error| error.to_string())?;
                if let Ok(text) = open.document.table().text() {
                    snapshots.push(lsp::Snapshot { path: new, text });
                }
            }
        }
    }
    for snapshot in &snapshots {
        let _ = state.lsp.sync(snapshot);
    }
    Ok(())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn create_entry(parent: String, name: String, is_directory: bool) -> Result<String, String> {
    let segments = validate_entry_name(&name, true)?;
    let mut target = PathBuf::from(&parent);
    for segment in &segments {
        target.push(segment);
    }
    if target.exists() {
        return Err(format!("{} already exists", target.display()));
    }
    if let Some(dir) = target.parent() {
        fs_err::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    if is_directory {
        fs_err::create_dir_all(&target).map_err(|error| error.to_string())?;
    } else {
        fs_err::File::create_new(&target).map_err(|error| error.to_string())?;
    }
    Ok(target.display().to_string())
}

fn transfer(
    state: &State<'_, EditorState>,
    source: &Path,
    target: &Path,
    copy: bool,
) -> Result<String, String> {
    if !source.exists() {
        return Err(format!("{} does not exist", source.display()));
    }
    if source.is_dir() && target.starts_with(source) {
        return Err("a folder cannot be moved into itself".to_owned());
    }
    if target == source && !copy {
        return Ok(target.display().to_string());
    }
    let target = if target.exists() {
        if !copy {
            return Err(format!("{} already exists", target.display()));
        }
        unique_copy_target(target)
    } else {
        target.to_path_buf()
    };
    if copy {
        copy_entry(source, &target)?;
    } else {
        let was_file = source.is_file();
        move_entry(source, &target)?;
        if was_file {
            /* The journal beside the file moves with it; a stale
             * journal at the target belongs to another document. */
            let old_journal = journal_beside(source);
            let new_journal = journal_beside(&target);
            if old_journal.exists() {
                let _ = fs_err::remove_file(&new_journal);
                let _ = fs_err::rename(&old_journal, &new_journal);
            }
        }
        rebind_open_documents(state, source, &target)?;
    }
    Ok(target.display().to_string())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn rename_entry(
    state: State<'_, EditorState>,
    path: String,
    new_name: String,
) -> Result<String, String> {
    let segments = validate_entry_name(&new_name, false)?;
    let source = PathBuf::from(&path);
    let target = source
        .parent()
        .ok_or("path has no parent directory")?
        .join(&segments[0]);
    transfer(&state, &source, &target, false)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn transfer_entry(
    state: State<'_, EditorState>,
    path: String,
    destination_directory: String,
    copy: bool,
) -> Result<String, String> {
    let source = PathBuf::from(&path);
    let name = source.file_name().ok_or("path has no file name")?;
    let target = PathBuf::from(&destination_directory).join(name);
    transfer(&state, &source, &target, copy)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn delete_entries(state: State<'_, EditorState>, paths: Vec<String>) -> Result<(), String> {
    let targets: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    let mut closed_paths = Vec::new();
    {
        let mut documents = lock(&state)?;
        let doomed: Vec<u64> = documents
            .order
            .iter()
            .copied()
            .filter(|id| {
                documents
                    .by_id
                    .get(id)
                    .and_then(|open| open.path())
                    .is_some_and(|path| targets.iter().any(|target| path.starts_with(target)))
            })
            .collect();
        for id in doomed {
            if let Some(open) = documents.by_id.get_mut(&id) {
                if let Some(path) = open.path().map(Path::to_path_buf) {
                    closed_paths.push(path);
                }
                if open.image.is_none() {
                    let _ = open.document.discard_journal();
                }
            }
            documents.by_id.remove(&id);
            documents.order.retain(|open_id| *open_id != id);
        }
    }
    for path in &closed_paths {
        state.lsp.closed(path);
    }
    let mut trash_paths: Vec<PathBuf> = targets
        .iter()
        .filter(|path| path.exists())
        .cloned()
        .collect();
    for target in &targets {
        let journal = journal_beside(target);
        if journal.exists() {
            trash_paths.push(journal);
        }
    }
    if !trash_paths.is_empty() {
        trash::delete_all(&trash_paths).map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn reveal_entry(path: String, app: AppHandle) -> Result<(), String> {
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn reorder_documents(
    state: State<'_, EditorState>,
    ids: Vec<u64>,
) -> Result<Vec<DocumentSummary>, String> {
    let result = {
        let mut documents = lock(&state)?;
        documents.order.sort_by_key(|id| {
            ids.iter()
                .position(|known| known == id)
                .unwrap_or(usize::MAX)
        });
        let summaries = summaries(&documents);
        drop(documents);
        summaries
    };
    Ok(result)
}

/// One settings document for the frontend.
#[derive(Serialize)]
pub struct SettingsFileDto {
    scope: String,
    path: String,
    text: String,
    exists: bool,
    recovered: bool,
}

/// Both settings documents for the frontend.
#[derive(Serialize)]
pub struct SettingsFilesDto {
    user: SettingsFileDto,
    workspace: SettingsFileDto,
}

impl From<SettingsFile> for SettingsFileDto {
    fn from(file: SettingsFile) -> Self {
        Self {
            scope: file.scope.label().to_owned(),
            path: file.path.display().to_string(),
            text: file.text,
            exists: file.exists,
            recovered: file.recovered,
        }
    }
}

fn parse_scope(scope: &str) -> Result<SettingsScope, String> {
    SettingsScope::from_label(scope).ok_or_else(|| format!("unknown settings scope {scope}"))
}

/// True when two paths name the same file, resolving symlinks
/// and relative spellings where the filesystem allows.
fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

/// Refuses a direct settings write over an open document: that
/// document's journal owns its text, and an external replacement
/// would strand unsaved edits. The frontend edits the open
/// settings document through the editor instead.
fn refuse_if_open(state: &State<'_, EditorState>, target: &Path) -> Result<(), String> {
    let documents = lock(state)?;
    let open = documents.id_for_path(target).is_some();
    drop(documents);
    if open {
        return Err("settings document is open; edit it in the editor".to_owned());
    }
    Ok(())
}

/// Loads user and workspace settings. The hint is an open
/// document path, used to find the workspace root. Missing files
/// load empty; nothing is created.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn load_settings(
    _state: State<'_, EditorState>,
    workspace_hint: Option<String>,
) -> Result<SettingsFilesDto, String> {
    let hint = workspace_hint.as_deref().map(Path::new);
    let files = palim_core::load_settings(hint).map_err(|error| error.to_string())?;
    Ok(SettingsFilesDto {
        user: files.user.into(),
        workspace: files.workspace.into(),
    })
}

/// Atomically replaces one settings document.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn write_settings(
    state: State<'_, EditorState>,
    scope: &str,
    text: &str,
    workspace_hint: Option<String>,
) -> Result<SettingsFileDto, String> {
    let scope = parse_scope(scope)?;
    let hint = workspace_hint.as_deref().map(Path::new);
    let target: PathBuf = match scope {
        SettingsScope::User => {
            palim_core::user_settings_path().map_err(|error| error.to_string())?
        }
        SettingsScope::Workspace => palim_core::workspace_settings_path(hint),
    };
    refuse_if_open(&state, &target)?;
    palim_core::write_settings(scope, text, hint)
        .map(SettingsFileDto::from)
        .map_err(|error| error.to_string())
}

/// Creates the settings template when missing, so the frontend
/// can open the document for editing.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn ensure_settings(
    state: State<'_, EditorState>,
    scope: &str,
    workspace_hint: Option<String>,
) -> Result<SettingsFileDto, String> {
    let scope = parse_scope(scope)?;
    let hint = workspace_hint.as_deref().map(Path::new);
    let target: PathBuf = match scope {
        SettingsScope::User => {
            palim_core::user_settings_path().map_err(|error| error.to_string())?
        }
        SettingsScope::Workspace => palim_core::workspace_settings_path(hint),
    };
    refuse_if_open(&state, &target)?;
    palim_core::ensure_settings(scope, hint)
        .map(SettingsFileDto::from)
        .map_err(|error| error.to_string())
}

/// Language-server state for a document (status bar).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn lsp_status(state: State<'_, EditorState>, id: u64) -> Result<lsp::LspStatus, String> {
    let path = {
        let documents = lock(&state)?;
        documents.by_id.get(&id).and_then(|open| {
            if open.image.is_some() {
                None
            } else {
                open.document.path().map(Path::to_path_buf)
            }
        })
    };
    Ok(state.lsp.status(path.as_deref()))
}

/// Published diagnostics for a document, in editor columns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn lsp_diagnostics(
    state: State<'_, EditorState>,
    id: u64,
) -> Result<Vec<lsp::LspDiagnostic>, String> {
    let path = {
        let documents = lock(&state)?;
        documents
            .by_id
            .get(&id)
            .and_then(|open| open.document.path().map(Path::to_path_buf))
    };
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    /* Line text for UTF-16 conversion, fetched per diagnostic
     * line through a short-lived lock each time. */
    let diagnostics = state.lsp.diagnostics(&path, &|line| {
        lock(&state)
            .ok()
            .and_then(|mut documents| {
                documents
                    .by_id
                    .get_mut(&id)
                    .and_then(|open| open.document.table().line_text(line).ok().flatten())
            })
            .unwrap_or_default()
    });
    Ok(diagnostics)
}

fn lsp_position(
    state: &State<'_, EditorState>,
    id: u64,
    line: usize,
) -> Result<(lsp::Snapshot, String), String> {
    let snapshot = lsp_snapshot(state, id)
        .ok_or_else(|| "document has no path yet; save it first".to_owned())?;
    let line_text = snapshot
        .text
        .lines()
        .nth(line)
        .unwrap_or_default()
        .to_owned();
    Ok((snapshot, line_text))
}

/// Completion candidates at a position. Syncs first, so the
/// server sees the exact text being completed.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn lsp_completion(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Vec<lsp::LspCompletion>, String> {
    let (snapshot, line_text) = lsp_position(&state, id, line)?;
    state.lsp.completion(&snapshot, line, column, &line_text)
}

/// Hover text at a position, or null when the server has none.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn lsp_hover(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Option<lsp::LspHover>, String> {
    let (snapshot, line_text) = lsp_position(&state, id, line)?;
    state.lsp.hover(&snapshot, line, column, &line_text)
}

/// Definition targets at a position, in editor columns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn lsp_definition(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Vec<lsp::LspLocation>, String> {
    let (snapshot, line_text) = lsp_position(&state, id, line)?;
    state.lsp.definition(&snapshot, line, column, &line_text)
}

/// Trims `WebKitGTK` features the editor never exercises.
///
/// Wry enables `WebGL`, `WebAudio`, and the page cache by default and
/// `WebKit` defaults to the web-browser cache model; Palim renders
/// one local document, so all of that is resident memory with no
/// user. Hardware acceleration stays on demand unless
/// `PALIM_HW_ACCEL=never` (or `always`) overrides it, and
/// `PALIM_MEM_LIMIT_MB` caps the web/network process memory
/// pressure limit when set.
#[cfg(target_os = "linux")]
fn trim_webview(app: &tauri::App) {
    use tauri::Manager as _;
    use webkit2gtk::{
        CacheModel, HardwareAccelerationPolicy, MemoryPressureSettings, SettingsExt as _,
        WebContextExt as _, WebViewExt as _, WebsiteDataManager,
    };

    if std::env::var("PALIM_TRIM").as_deref() == Ok("off") {
        return;
    }

    if let Ok(limit) = std::env::var("PALIM_MEM_LIMIT_MB") {
        if let Ok(limit) = limit.parse::<u32>() {
            let mut pressure = MemoryPressureSettings::new();
            pressure.set_memory_limit(limit);
            pressure.set_poll_interval(5.0);
            WebsiteDataManager::set_memory_pressure_settings(&mut pressure);
        }
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let mode = std::env::var("PALIM_TRIM").unwrap_or_default();
    let _ = window.with_webview(move |platform| {
        let view = platform.inner();
        if mode != "settings" {
            if let Some(context) = view.context() {
                context.set_cache_model(CacheModel::DocumentViewer);
            }
        }
        if mode == "cache" {
            return;
        }
        let Some(settings) = view.settings() else {
            return;
        };
        settings.set_enable_webgl(false);
        settings.set_enable_webaudio(false);
        settings.set_enable_media(false);
        settings.set_enable_media_stream(false);
        settings.set_enable_mediasource(false);
        settings.set_enable_encrypted_media(false);
        settings.set_enable_media_capabilities(false);
        settings.set_enable_webrtc(false);
        settings.set_enable_mock_capture_devices(false);
        settings.set_enable_page_cache(false);
        settings.set_enable_offline_web_application_cache(false);
        settings.set_enable_html5_database(false);
        settings.set_enable_dns_prefetching(false);
        settings.set_enable_fullscreen(false);
        settings.set_enable_back_forward_navigation_gestures(false);
        settings.set_enable_spatial_navigation(false);
        settings.set_enable_site_specific_quirks(false);
        settings.set_enable_hyperlink_auditing(false);
        settings.set_javascript_can_open_windows_automatically(false);
        match std::env::var("PALIM_HW_ACCEL").as_deref() {
            Ok("never") => {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            }
            Ok("always") => {
                settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
            }
            _ => {}
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn trim_webview(_app: &tauri::App) {}

/// Parent pid from a `/proc/<pid>/stat` line, whose comm field
/// may itself contain spaces and parentheses.
#[cfg(target_os = "linux")]
fn stat_parent_pid(stat: &str) -> Option<u32> {
    let after_comm = stat.rsplit_once(')')?.1;
    after_comm.split_whitespace().nth(1)?.parse().ok()
}

/// Evicts `WebKit`'s network process once the frontend has loaded.
///
/// `WebKitGTK` has no API to disable that process: it spawns with
/// the web context and costs roughly 22 MiB PSS idle, managing
/// network loads, caches, and storage. Palim's frontend does none
/// of that -- the CSP limits it to its own custom protocol, IPC
/// and grammar assets ride that protocol, settings live in files
/// owned by Rust, and any future networking (LSP, database,
/// plugin registry) belongs to the Rust backend, not the
/// webview. Verified on `WebKitGTK` 2.52: after eviction the UI,
/// Tauri IPC, journaled edits, and lazy tree-sitter grammar
/// fetches all keep working and the process does not respawn;
/// `WebKit` would only relaunch it for a real network or storage
/// load, which the frontend never makes. The delay lets startup
/// storage reads (legacy key-binding migration) settle first.
/// `PALIM_KEEP_NETWORK_PROCESS=1` opts out, as does
/// `PALIM_TRIM=off`.
#[cfg(target_os = "linux")]
fn evict_network_process() {
    use std::sync::atomic::{AtomicBool, Ordering};

    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.swap(true, Ordering::SeqCst)
        || std::env::var_os("PALIM_KEEP_NETWORK_PROCESS").is_some()
        || std::env::var("PALIM_TRIM").as_deref() == Ok("off")
    {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let own_pid = std::process::id();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<u32>().ok())
            else {
                continue;
            };
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if stat_parent_pid(&stat) != Some(own_pid) {
                continue;
            }
            let cmdline =
                std::fs::read_to_string(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if !cmdline.contains("WebKitNetworkProcess") {
                continue;
            }
            if let Ok(pid) = i32::try_from(pid) {
                // SAFETY: pid is a direct child verified above to
                // be the WebKit network process; SIGTERM is the
                // ordinary termination request WebKit itself
                // handles by relaunching on demand.
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    });
}

#[cfg(not(target_os = "linux"))]
fn evict_network_process() {}

/// Runs the Palim desktop application.
///
/// # Panics
///
/// Panics if the Tauri runtime fails to start.
pub fn run() {
    // The frontend is editor chrome; heavy work runs in Rust and
    // WASM. JavaScriptCore's optimizing JIT tiers (DFG/FTL) cost
    // resident memory for no editor-visible gain, so default them
    // off on Linux unless the user already set them. Must happen
    // before the web process spawns to be inherited.
    #[cfg(target_os = "linux")]
    for key in ["JSC_useDFGJIT", "JSC_useFTLJIT"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "false");
        }
    }
    tauri::Builder::default()
        .on_page_load(|_window, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                evict_network_process();
            }
        })
        .setup(|app| {
            trim_webview(app);
            Ok(())
        })
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(EditorState::default())
        .invoke_handler(tauri::generate_handler![
            open_document,
            new_document,
            activate_document,
            list_documents,
            close_document,
            get_lines,
            get_image_data,
            insert_text,
            delete_range,
            undo,
            redo,
            save,
            save_as,
            find,
            set_encoding,
            set_line_ending,
            replace_all,
            set_filter,
            get_filtered_lines,
            row_of_line,
            poll_tail,
            pick_open_file,
            pick_save_file,
            pick_open_directory,
            list_directory,
            create_entry,
            rename_entry,
            transfer_entry,
            delete_entries,
            reveal_entry,
            reorder_documents,
            load_settings,
            write_settings,
            ensure_settings,
            lsp_status,
            lsp_diagnostics,
            lsp_completion,
            lsp_hover,
            lsp_definition
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Palim");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("palim-shell-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("note.txt");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn documents_keep_tab_order_and_find_by_path() {
        let first = temp_file("order-first", "one");
        let second = temp_file("order-second", "two");
        let mut documents = Documents::default();
        let first_id = documents.insert(Document::open(&first).unwrap(), None);
        let untitled_id = documents.insert(Document::untitled(), Some("Untitled-1".to_owned()));
        let second_id = documents.insert(Document::open(&second).unwrap(), None);
        assert_eq!(documents.order, vec![first_id, untitled_id, second_id]);
        assert_eq!(documents.id_for_path(&first), Some(first_id));
        assert_eq!(documents.id_for_path(&second), Some(second_id));
        let names: Vec<String> = summaries(&documents)
            .into_iter()
            .map(|summary| summary.name)
            .collect();
        assert_eq!(names, vec!["note.txt", "Untitled-1", "note.txt"]);
        assert!(documents.get_mut(999).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stat_parent_pid_parses_past_comm() {
        assert_eq!(
            stat_parent_pid("123 (WebKitNetworkPr) S 45 123 123 0 -1"),
            Some(45)
        );
        assert_eq!(stat_parent_pid("7 (a b) c) R 9 7 7 0 -1"), Some(9));
        assert_eq!(stat_parent_pid("garbage"), None);
    }

    #[test]
    fn directory_listing_is_one_level_directories_first() {
        let root =
            std::env::temp_dir().join(format!("palim-shell-test-{}-listing", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src").join("nested")).unwrap();
        std::fs::create_dir_all(root.join(".palim")).unwrap();
        std::fs::write(root.join("README.md"), "hi").unwrap();
        std::fs::write(root.join("src").join("main.rs"), "fn main() {}").unwrap();

        let listing = list_directory_at(&root, 2000).unwrap();
        let names: Vec<&str> = listing
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec![".palim", "src", "README.md"]);
        assert!(listing.entries[1].is_directory);
        assert!(!listing.truncated);

        let capped = list_directory_at(&root, 2).unwrap();
        assert_eq!(capped.entries.len(), 2);
        assert!(capped.truncated);
        assert!(list_directory_at(&root.join("README.md"), 2000).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn image_documents_are_read_only_views() {
        assert_eq!(
            image_mime_for_path(Path::new("photo.WEBP")),
            Some("image/webp")
        );
        assert_eq!(
            image_mime_for_path(Path::new("photo.avif")),
            Some("image/avif")
        );
        assert_eq!(image_mime_for_path(Path::new("logo.svg")), None);
        assert_eq!(image_mime_for_path(Path::new("notes.md")), None);

        let mut documents = Documents::default();
        let id = documents.insert_image(ImageDocument {
            path: PathBuf::from("/tmp/photo.png"),
            mime: "image/png",
            bytes: 1234,
        });
        assert_eq!(documents.id_for_path(Path::new("/tmp/photo.png")), Some(id));
        let open = documents.get_mut(id).unwrap();
        assert!(ensure_text(open).is_err());
        let summary = &summaries(&documents)[0];
        assert_eq!(summary.kind, "image");
        assert_eq!(summary.name, "photo.png");
        assert!(!summary.dirty);
        let stats = stats(id, documents.get_mut(id).unwrap());
        assert_eq!(stats.kind, "image");
        assert_eq!(stats.image_mime.as_deref(), Some("image/png"));
        assert_eq!(stats.bytes, 1234);
        assert_eq!(stats.lines, 0);
    }

    #[test]
    fn editing_one_document_leaves_the_other_alone() {
        let first = temp_file("independent-first", "one");
        let second = temp_file("independent-second", "two");
        let mut documents = Documents::default();
        let first_id = documents.insert(Document::open(&first).unwrap(), None);
        let second_id = documents.insert(Document::open(&second).unwrap(), None);
        documents
            .get_mut(first_id)
            .unwrap()
            .document
            .insert(3, "!")
            .unwrap();
        assert!(documents.get_mut(first_id).unwrap().document.is_dirty());
        assert!(!documents.get_mut(second_id).unwrap().document.is_dirty());
        assert_eq!(
            documents
                .get_mut(second_id)
                .unwrap()
                .document
                .table()
                .text()
                .unwrap(),
            "two"
        );
    }
}
