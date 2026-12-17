use std::path::{Path, PathBuf};

use palim_core::{SettingsFile, SettingsScope};
use serde::Serialize;
use tauri::State;

use crate::state::{lock, EditorState};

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

pub fn parse_scope(scope: &str) -> Result<SettingsScope, String> {
    SettingsScope::from_label(scope).ok_or_else(|| format!("unknown settings scope {scope}"))
}

/// True when two paths name the same file, resolving symlinks
/// and relative spellings where the filesystem allows.
pub fn same_path(left: &Path, right: &Path) -> bool {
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
pub fn refuse_if_open(state: &State<'_, EditorState>, target: &Path) -> Result<(), String> {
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
pub fn load_settings(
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
pub fn write_settings(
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
pub fn ensure_settings(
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
