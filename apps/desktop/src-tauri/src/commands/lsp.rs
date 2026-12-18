//! Language-server commands. Every command runs on a
//! blocking thread: a server round trip can take the full
//! request timeout, and none of that may stall the command
//! thread that editing depends on.

use std::path::{Path, PathBuf};

use tauri::State;

use crate::lsp;
use crate::state::{lock, lsp_snapshot, lsp_sync_async, EditorState};

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

fn document_path(state: &EditorState, id: u64) -> Option<PathBuf> {
    let documents = lock(state).ok()?;
    documents.by_id.get(&id).and_then(|open| {
        if open.image.is_some() {
            None
        } else {
            open.document.path().map(Path::to_path_buf)
        }
    })
}

/// Language-server state for a document (status bar).
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_status(state: State<'_, EditorState>, id: u64) -> Result<lsp::LspStatus, String> {
    let state = state.inner().clone();
    blocking(move || {
        let path = document_path(&state, id);
        Ok(state.lsp.status(path.as_deref()))
    })
    .await
}

/// Published diagnostics for a document, in editor columns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_diagnostics(
    state: State<'_, EditorState>,
    id: u64,
) -> Result<Vec<lsp::LspDiagnostic>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let Some(path) = document_path(&state, id) else {
            return Ok(Vec::new());
        };
        /* Line text for UTF-16 conversion, fetched per
         * diagnostic line through a short-lived lock. */
        Ok(state.lsp.diagnostics(&path, &|line| {
            lock(&state)
                .ok()
                .and_then(|mut documents| {
                    documents
                        .by_id
                        .get_mut(&id)
                        .and_then(|open| open.document.table().line_text(line).ok().flatten())
                })
                .unwrap_or_default()
        }))
    })
    .await
}

pub fn lsp_position(
    state: &EditorState,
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
pub async fn lsp_completion(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Vec<lsp::LspCompletion>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state.lsp.completion(&snapshot, line, column, &line_text)
    })
    .await
}

/// Hover text at a position, or null when the server has none.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_hover(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Option<lsp::LspHover>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state.lsp.hover(&snapshot, line, column, &line_text)
    })
    .await
}

/// Definition targets at a position, in editor columns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_definition(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Vec<lsp::LspLocation>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state.lsp.definition(&snapshot, line, column, &line_text)
    })
    .await
}

/// Whether the symbol at a position can be renamed.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_prepare_rename(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Option<lsp::LspPrepareRename>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state
            .lsp
            .prepare_rename(&snapshot, line, column, &line_text)
    })
    .await
}

/// Renames the symbol at a position. Returns the workspace
/// edit; applying it is a separate explicit step.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_rename(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
    new_name: String,
) -> Result<lsp::LspWorkspaceEdit, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state
            .lsp
            .rename(&snapshot, line, column, &line_text, &new_name)
    })
    .await
}

/// References to the symbol at a position, capped.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_references(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Vec<lsp::LspLocation>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state.lsp.references(&snapshot, line, column, &line_text)
    })
    .await
}

/// Code actions for a selection range (a point when the
/// start and end match).
#[tauri::command]
#[allow(clippy::needless_pass_by_value, clippy::too_many_arguments)]
pub async fn lsp_code_actions(
    state: State<'_, EditorState>,
    id: u64,
    start_line: usize,
    start_column: usize,
    end_line: usize,
    end_column: usize,
) -> Result<Vec<lsp::LspCodeAction>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, start_text) = lsp_position(&state, id, start_line)?;
        let end_text = snapshot
            .text
            .lines()
            .nth(end_line)
            .unwrap_or_default()
            .to_owned();
        state.lsp.code_actions(
            &snapshot,
            &lsp::CodeActionRange {
                start_line,
                start_column,
                start_text,
                end_line,
                end_column,
                end_text,
            },
        )
    })
    .await
}

/// Resolves one code action's edit on demand.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_resolve_code_action(
    state: State<'_, EditorState>,
    id: u64,
    action: lsp::LspCodeAction,
) -> Result<lsp::LspCodeAction, String> {
    let state = state.inner().clone();
    blocking(move || {
        let snapshot = lsp_snapshot(&state, id)
            .ok_or_else(|| "document has no path yet; save it first".to_owned())?;
        state.lsp.resolve_code_action(&snapshot, &action)
    })
    .await
}

/// Executes a code-action command. Edits the server sends
/// back are applied like any workspace edit, contained to
/// `workspace_root` and open documents, and summarized.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_execute_command(
    state: State<'_, EditorState>,
    id: u64,
    command: lsp::LspCommand,
    workspace_root: Option<String>,
) -> Result<lsp::LspApplySummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        let snapshot = lsp_snapshot(&state, id)
            .ok_or_else(|| "document has no path yet; save it first".to_owned())?;
        let root = workspace_root.as_deref().map(Path::new);
        let mut summary = lsp::LspApplySummary::default();
        let mut open_ids: Vec<u64> = Vec::new();
        state.lsp.execute_command(
            &snapshot,
            &command.command,
            command.arguments.as_ref(),
            &mut |edit| {
                let outcome = super::lsp_apply::apply_workspace_edit(&state, root, edit)?;
                summary.files += outcome.summary.files;
                summary.edits += outcome.summary.edits;
                summary.saved_files += outcome.summary.saved_files;
                open_ids.extend(outcome.open_ids);
                Ok(())
            },
        )?;
        for open_id in open_ids {
            lsp_sync_async(&state, open_id);
        }
        Ok(summary)
    })
    .await
}

/// Applies a workspace edit from rename or a code action,
/// contained to `workspace_root` and open documents.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_apply_edit(
    state: State<'_, EditorState>,
    edit: lsp::LspWorkspaceEdit,
    workspace_root: Option<String>,
) -> Result<lsp::LspApplySummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        let outcome = super::lsp_apply::apply_workspace_edit(
            &state,
            workspace_root.as_deref().map(Path::new),
            &edit,
        )?;
        for open_id in outcome.open_ids {
            lsp_sync_async(&state, open_id);
        }
        Ok(outcome.summary)
    })
    .await
}

/// Signature help at a call site, or null outside one.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn lsp_signature_help(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
    column: usize,
) -> Result<Option<lsp::LspSignatureHelp>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (snapshot, line_text) = lsp_position(&state, id, line)?;
        state
            .lsp
            .signature_help(&snapshot, line, column, &line_text)
    })
    .await
}
