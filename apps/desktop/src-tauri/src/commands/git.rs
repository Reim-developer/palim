//! Git panel commands: thin, asynchronous wrappers over
//! `crate::git`, so status and diff never block the UI thread.

use std::path::PathBuf;

use crate::git::{self, GitAction, GitCommit, GitDiff, GitStatus};

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

/// Branch, upstream distance, and changed files for the
/// repository containing the workspace folder.
#[tauri::command]
pub async fn git_status(root: String) -> Result<GitStatus, String> {
    blocking(move || git::status(&PathBuf::from(root))).await
}

/// Bounded diff of one repository-relative path.
#[tauri::command]
pub async fn git_diff(root: String, path: String, staged: bool) -> Result<GitDiff, String> {
    blocking(move || git::diff(&PathBuf::from(root), &path, staged)).await
}

/// Stages the named paths. Explicit: nothing else is staged.
#[tauri::command]
pub async fn git_stage(root: String, paths: Vec<String>) -> Result<GitAction, String> {
    blocking(move || git::stage(&PathBuf::from(root), &paths)).await
}

/// Unstages the named paths, restoring their index entries
/// from HEAD.
#[tauri::command]
pub async fn git_unstage(root: String, paths: Vec<String>) -> Result<GitAction, String> {
    blocking(move || git::unstage(&PathBuf::from(root), &paths)).await
}

/// Commits exactly what is staged, with the given message.
#[tauri::command]
pub async fn git_commit(root: String, message: String) -> Result<GitCommit, String> {
    blocking(move || git::commit(&PathBuf::from(root), &message)).await
}
