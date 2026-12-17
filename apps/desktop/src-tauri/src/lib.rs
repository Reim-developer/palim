#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Palim desktop shell: Tauri commands over `palim-core`.
//!
//! The frontend renders a virtualized window of lines and sends edits
//! as (line, column) operations against a document id; every open
//! document, its journal, and its undo history live here in Rust, so
//! the GUI never holds a whole file. Opening a path that is already
//! open activates the existing document instead of opening a second
//! copy, which would fight over the same journal.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use palim_core::{Document, LineEnding, SettingsFile, SettingsScope, TextEncoding};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

/// One open document and, while it is untitled, its display name.
struct OpenDocument {
    document: Document,
    untitled_name: Option<String>,
}

impl OpenDocument {
    fn name(&self) -> String {
        self.document.path().map_or_else(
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
                untitled_name,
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
                .and_then(|open| open.document.path())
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
}

/// Document statistics returned to the frontend.
#[derive(Serialize)]
#[allow(clippy::struct_excessive_bools)] // Serialized DTO, not state machine.
pub struct Stats {
    id: u64,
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
    name: String,
    path: Option<String>,
    dirty: bool,
}

fn stats(id: u64, open: &mut OpenDocument) -> Stats {
    let name = open.name();
    let document = &mut open.document;
    Stats {
        id,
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
                name: open.name(),
                path: open.document.path().map(|path| path.display().to_string()),
                dirty: open.document.is_dirty(),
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
        return Ok(stats(id, documents.get_mut(id)?));
    }
    let document = Document::open(path).map_err(|error| error.to_string())?;
    let id = documents.insert(document, None);
    Ok(stats(id, documents.get_mut(id)?))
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
    if discard {
        documents
            .get_mut(id)?
            .document
            .discard_journal()
            .map_err(|error| error.to_string())?;
    }
    documents.by_id.remove(&id);
    documents.order.retain(|open_id| *open_id != id);
    let result = summaries(&documents);
    drop(documents);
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
        let document = &mut open.document;
        let total = document.table().line_count();
        let mut lines = Vec::new();
        for line in start..(start + count).min(total) {
            lines.push(
                document
                    .table()
                    .line_text(line)
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default(),
            );
        }
        Ok(lines)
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
    with_document(&state, id, |open| {
        let offset = offset_of(&mut open.document, line, column)?;
        open.document
            .insert(offset, text)
            .map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    })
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
    with_document(&state, id, |open| {
        let start = offset_of(&mut open.document, start_line, start_column)?;
        let end = offset_of(&mut open.document, end_line, end_column)?;
        open.document
            .delete(start..end)
            .map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn undo(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    with_document(&state, id, |open| {
        open.document.undo().map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn redo(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    with_document(&state, id, |open| {
        open.document.redo().map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn save(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    with_document(&state, id, |open| {
        open.document.save().map_err(|error| error.to_string())?;
        Ok(stats(id, open))
    })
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
    open.document
        .save_as(path)
        .map_err(|error| error.to_string())?;
    open.untitled_name = None;
    let result = stats(id, open);
    drop(documents);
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
        let document = &mut open.document;
        let offsets = document.table().find_all(query);
        let total = offsets.len();
        let mut matches = Vec::new();
        for offset in offsets.into_iter().take(FIND_LIMIT) {
            // Binary search the line whose start is the greatest
            // start not past the match offset.
            let total = document.table().line_count();
            let (mut low, mut high) = (0, total);
            while low + 1 < high {
                let mid = low + (high - low) / 2;
                match document.table().line_start(mid) {
                    Some(start) if start <= offset => low = mid,
                    _ => high = mid,
                }
            }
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
    with_document(&state, id, |open| {
        match mode {
            "convert" => open.document.set_encoding(encoding),
            "reopen" => open
                .document
                .reopen_with_encoding(encoding)
                .map_err(|error| error.to_string())?,
            other => return Err(format!("unknown encoding mode {other}")),
        }
        Ok(stats(id, open))
    })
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
    with_document(&state, id, |open| {
        let replaced = open
            .document
            .replace_all(query, replacement)
            .map_err(|error| error.to_string())?;
        Ok(ReplaceResult {
            stats: stats(id, open),
            replaced,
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
        let is_symlink = entry
            .file_type()
            .is_ok_and(|kind| kind.is_symlink());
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

/// Runs the Palim desktop application.
///
/// # Panics
///
/// Panics if the Tauri runtime fails to start.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(EditorState::default())
        .invoke_handler(tauri::generate_handler![
            open_document,
            new_document,
            activate_document,
            list_documents,
            close_document,
            get_lines,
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
            pick_open_file,
            pick_save_file,
            pick_open_directory,
            list_directory,
            load_settings,
            write_settings,
            ensure_settings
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
