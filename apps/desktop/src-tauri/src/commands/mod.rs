//! Tauri commands, grouped by the surface they serve.

pub mod database;
pub mod documents;
pub mod files;
pub mod git;
pub mod image_edit;
pub mod lsp;
pub mod lsp_apply;
pub mod plugin;
pub mod review;
pub mod search;
pub mod settings;
pub mod terminal;

use std::path::Path;

/// Runs work on a blocking thread so a slow call never
/// stalls the command thread editing depends on. The one
/// copy every command module shares.
pub async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

/// Display name for a path: its final component, or the
/// whole path when it has none.
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}
