use std::path::Path;

use tauri::State;

use crate::lsp;
use crate::state::{lock, lsp_snapshot, EditorState};

/// Language-server state for a document (status bar).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn lsp_status(state: State<'_, EditorState>, id: u64) -> Result<lsp::LspStatus, String> {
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
pub fn lsp_diagnostics(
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

pub fn lsp_position(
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
pub fn lsp_completion(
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
pub fn lsp_hover(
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
pub fn lsp_definition(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Vec<lsp::LspLocation>, String> {
    let (snapshot, line_text) = lsp_position(&state, id, line)?;
    state.lsp.definition(&snapshot, line, column, &line_text)
}
