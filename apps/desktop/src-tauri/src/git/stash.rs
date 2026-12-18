//! Explicit stash actions.
//!
//! Pushing a stash names its message and whether untracked
//! files and the index are included; nothing is stashed as
//! a side effect of another action. Popping applies one
//! named entry and drops it only when the apply succeeds,
//! which is libgit2's `stash_pop` contract.

use std::path::Path;

use git2::Repository;
use serde::Serialize;

use super::open;
use super::status::short_id;

/// Most stash entries returned in one listing.
pub const STASH_LIMIT: usize = 200;

/// One stash entry.
#[derive(Serialize)]
pub struct GitStashEntry {
    /// Position in the stash list, 0 newest. Indices shift
    /// after every push, pop, and drop, so the panel
    /// refreshes the list after each action.
    pub index: usize,
    /// The stash message as libgit2 reports it.
    pub message: String,
    /// Short id of the stash commit.
    pub id: String,
}

fn repository_at(root: &Path) -> Result<Repository, String> {
    open(root)?.ok_or_else(|| "This folder is not in a Git repository".to_owned())
}

/// Lists stash entries, newest first.
pub fn stash_list(root: &Path) -> Result<Vec<GitStashEntry>, String> {
    let mut repository = repository_at(root)?;
    let mut entries = Vec::new();
    repository
        .stash_foreach(|index, message, id| {
            if entries.len() < STASH_LIMIT {
                entries.push(GitStashEntry {
                    index,
                    message: message.chars().take(500).collect(),
                    id: short_id(*id),
                });
            }
            entries.len() < STASH_LIMIT
        })
        .map_err(|error| error.message().to_owned())?;
    Ok(entries)
}

/// Stashes local changes with an explicit message.
/// `include_untracked` and `keep_index` are the caller's
/// explicit choices; ignored files are never stashed.
pub fn stash_push(
    root: &Path,
    message: &str,
    include_untracked: bool,
    keep_index: bool,
) -> Result<GitStashEntry, String> {
    let message = message.trim();
    if message.len() > 500 || message.contains('\0') {
        return Err("The stash message is too long".to_owned());
    }
    let mut repository = repository_at(root)?;
    let signature = repository
        .signature()
        .map_err(|_| "Set user.name and user.email in your Git config to stash".to_owned())?;
    let mut flags = git2::StashFlags::empty();
    if include_untracked {
        flags |= git2::StashFlags::INCLUDE_UNTRACKED;
    }
    if keep_index {
        flags |= git2::StashFlags::KEEP_INDEX;
    }
    let message = if message.is_empty() {
        None
    } else {
        Some(message)
    };
    let id = repository
        .stash_save2(&signature, message, Some(flags))
        .map_err(|error| {
            if error.code() == git2::ErrorCode::NotFound {
                "Nothing to stash".to_owned()
            } else {
                error.message().to_owned()
            }
        })?;
    Ok(GitStashEntry {
        index: 0,
        message: message.unwrap_or_default().to_owned(),
        id: short_id(id),
    })
}

/// Applies one stash entry and drops it on success. A
/// conflicted apply keeps the entry, so no work is lost by
/// trying.
pub fn stash_pop(root: &Path, index: usize) -> Result<(), String> {
    let mut repository = repository_at(root)?;
    repository
        .stash_pop(index, None)
        .map_err(|error| error.message().to_owned())
}

/// Drops one stash entry without applying it. This is the
/// destructive action; the panel confirms before calling.
pub fn stash_drop(root: &Path, index: usize) -> Result<(), String> {
    let mut repository = repository_at(root)?;
    repository
        .stash_drop(index)
        .map_err(|error| error.message().to_owned())
}
