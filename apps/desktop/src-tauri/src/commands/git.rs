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

/// Local and remote-tracking branches.
#[tauri::command]
pub async fn git_branches(root: String) -> Result<git::GitBranches, String> {
    blocking(move || git::branches(&PathBuf::from(root))).await
}

/// Creates a branch at HEAD; `checkout` switches to it only
/// when explicitly requested.
#[tauri::command]
pub async fn git_create_branch(
    root: String,
    name: String,
    checkout: bool,
) -> Result<git::GitBranch, String> {
    blocking(move || git::create_branch(&PathBuf::from(root), &name, checkout)).await
}

/// Switches to a local branch with a safe checkout.
#[tauri::command]
pub async fn git_switch_branch(root: String, name: String) -> Result<(), String> {
    blocking(move || git::switch_branch(&PathBuf::from(root), &name)).await
}

/// Deletes a local branch that is not current.
#[tauri::command]
pub async fn git_delete_branch(
    root: String,
    name: String,
    force_unmerged: bool,
) -> Result<(), String> {
    blocking(move || git::delete_branch(&PathBuf::from(root), &name, force_unmerged)).await
}

/// Stash entries, newest first.
#[tauri::command]
pub async fn git_stash_list(root: String) -> Result<Vec<git::GitStashEntry>, String> {
    blocking(move || git::stash_list(&PathBuf::from(root))).await
}

/// Stashes local changes with explicit options.
#[tauri::command]
pub async fn git_stash_push(
    root: String,
    message: String,
    include_untracked: bool,
    keep_index: bool,
) -> Result<git::GitStashEntry, String> {
    blocking(move || {
        git::stash_push(
            &PathBuf::from(root),
            &message,
            include_untracked,
            keep_index,
        )
    })
    .await
}

/// Applies and drops one stash entry on success.
#[tauri::command]
pub async fn git_stash_pop(root: String, index: usize, id: String) -> Result<(), String> {
    blocking(move || git::stash_pop(&PathBuf::from(root), index, &id)).await
}

/// Drops one stash entry without applying it.
#[tauri::command]
pub async fn git_stash_drop(root: String, index: usize, id: String) -> Result<(), String> {
    blocking(move || git::stash_drop(&PathBuf::from(root), index, &id)).await
}

/// Configured remotes, URLs redacted.
#[tauri::command]
pub async fn git_remotes(root: String) -> Result<Vec<git::GitRemote>, String> {
    blocking(move || git::remotes(&PathBuf::from(root))).await
}

/// Fetches from one named remote. Credentials are for this
/// call only and are never stored.
#[tauri::command]
pub async fn git_fetch(
    root: String,
    remote: String,
    prune: bool,
    credentials: git::GitCredentials,
) -> Result<git::GitTransfer, String> {
    blocking(move || git::fetch(&PathBuf::from(root), &remote, prune, &credentials)).await
}

/// Pushes one branch to one named remote, never forced.
#[tauri::command]
pub async fn git_push(
    root: String,
    remote: String,
    branch: Option<String>,
    set_upstream: bool,
    credentials: git::GitCredentials,
) -> Result<git::GitTransfer, String> {
    blocking(move || {
        git::push(
            &PathBuf::from(root),
            &remote,
            branch.as_deref(),
            set_upstream,
            &credentials,
        )
    })
    .await
}
