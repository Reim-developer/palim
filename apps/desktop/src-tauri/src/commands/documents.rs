use std::path::Path;

use palim_core::Document;
use serde::Serialize;
use tauri::State;

use crate::state::{
    ensure_text, image_mime_for_path, lock, lsp_sync_async, offset_of, stats, summaries,
    with_document, DocumentSummary, EditorState, ImageDocument, Stats, MAX_IMAGE_BYTES,
};

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn open_document(state: State<'_, EditorState>, path: &str) -> Result<Stats, String> {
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
pub fn new_document(state: State<'_, EditorState>) -> Result<Stats, String> {
    let mut documents = lock(&state)?;
    documents.untitled_counter += 1;
    let name = format!("Untitled-{}", documents.untitled_counter);
    let id = documents.insert(Document::untitled(), Some(name));
    Ok(stats(id, documents.get_mut(id)?))
}

/// Returns statistics for an already open document (tab switch).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn activate_document(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
    with_document(&state, id, |open| Ok(stats(id, open)))
}

/// Every open document in tab order.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn list_documents(state: State<'_, EditorState>) -> Result<Vec<DocumentSummary>, String> {
    let documents = lock(&state)?;
    Ok(summaries(&documents))
}

/// Closes a document. With `discard`, its journal is checkpointed
/// first so reopening the file does not recover edits the user
/// explicitly chose not to save; without it, a dirty document's
/// journal stays on disk and recovery still offers the edits.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn close_document(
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
pub fn get_lines(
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
pub fn get_image_data(state: State<'_, EditorState>, id: u64) -> Result<ImageDataDto, String> {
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
pub fn insert_text(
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
pub fn delete_range(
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
pub fn undo(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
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
pub fn redo(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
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
pub fn save(state: State<'_, EditorState>, id: u64) -> Result<Stats, String> {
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
pub fn save_as(state: State<'_, EditorState>, id: u64, path: &str) -> Result<Stats, String> {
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
