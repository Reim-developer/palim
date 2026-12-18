//! Git panel backend, over the `git2` bindings to libgit2.
//!
//! Library choice: `gix` (gitoxide) is pure Rust, but its status
//! and commit-creation surfaces are still maturing; `git2` covers
//! status, diff, index, commit, branches, stash, and remotes in
//! one mature library. Fetch and push are explicit commands
//! naming the remote, with credentials supplied per action and
//! never stored; nothing talks to a remote on its own.
//! libgit2 also never runs repository code -- hooks, external
//! diff drivers, textconv, and clean/smudge filter drivers from
//! repository config are not executed -- so opening a hostile
//! repository cannot run anything. The honest cost of that is
//! that commits skip hooks and staging does not apply external
//! filters (for example Git LFS pointers are not created).
//!
//! Every mutation is explicit: staging, unstaging, and committing
//! happen only through their own commands, one named path at a
//! time. Status and diff are read-only; in particular status does
//! not refresh (write) the index.
//!
//! All output is bounded: the status list, the diff lines, the
//! diff bytes, and each diff line have caps, and every cap that
//! bites is reported instead of silently hiding data.

mod actions;
mod branches;
mod diff;
mod remote;
mod stash;
mod status;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_more;

pub use actions::{commit, stage, unstage, GitAction};
pub use branches::{branches, create_branch, delete_branch, switch_branch, GitBranch, GitBranches};
pub use diff::{diff, GitDiff};
pub use remote::{fetch, push, remotes, GitCredentials, GitRemote, GitTransfer};
pub use stash::{stash_drop, stash_list, stash_pop, stash_push, GitStashEntry};
pub use status::{status, GitStatus};

use std::path::{Component, Path, PathBuf};

use git2::Repository;
use serde::Serialize;

/// Status entries returned per refresh; totals stay true.
pub const STATUS_LIMIT: usize = 2000;
/// Diff lines returned per file.
pub const DIFF_LINE_LIMIT: usize = 2000;
/// Diff text bytes returned per file.
pub const DIFF_BYTE_LIMIT: usize = 256 * 1024;
/// Characters kept from one diff line.
pub const DIFF_LINE_CHAR_LIMIT: usize = 1000;
/// Paths accepted in one stage or unstage call. The panel sends
/// one entry (two paths for a rename); the cap only bounds abuse.
pub const PATHS_LIMIT: usize = 256;
/// Longest repository-relative path accepted, in bytes.
pub const PATH_BYTE_LIMIT: usize = 4096;
/// Longest commit message accepted, in characters.
pub const MESSAGE_CHAR_LIMIT: usize = 10_000;

/// Outcome of a commit: the new commit id, short form for display.
#[derive(Serialize)]
pub struct GitCommit {
    pub id: String,
    pub short_id: String,
}

/// Opens the repository containing `root` (the workspace folder,
/// which may be the repository root or a folder inside it).
///
/// A folder outside any repository is not an error here: callers
/// that report status turn it into a plain "not a repository"
/// state. Every other failure (a corrupt repository, dubious
/// ownership, a bare repository) is an error with the reason.
pub fn open(root: &Path) -> Result<Option<Repository>, String> {
    if root.as_os_str().is_empty() {
        return Ok(None);
    }
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    match Repository::discover(root) {
        Ok(repository) => {
            if repository.is_bare() || repository.workdir().is_none() {
                Err("This is a bare repository; it has no working tree to show".to_owned())
            } else {
                Ok(Some(repository))
            }
        }
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error.message().to_owned()),
    }
}

/// The repository at `root`, or the plain error every
/// mutation reports when the folder is in none.
pub(super) fn repository_at(root: &Path) -> Result<Repository, String> {
    open(root)?.ok_or_else(|| "This folder is not in a Git repository".to_owned())
}

/// Validates one repository-relative path from the frontend.
///
/// The path must be relative, `/`-separated, and stay inside the
/// repository: absolute paths, `..` and `.` segments, empty
/// segments, backslashes (a separator on Windows, so `..\` must
/// not slip through), NUL bytes, and any `.git` segment are
/// refused. So are the Windows-only aliases, on every platform,
/// because a path accepted here is later opened on Windows:
/// a segment ending in a dot or space (Windows strips both, so
/// `config.` and `config ` name `config`), a colon anywhere in
/// a segment (drive prefix or an NTFS alternate data stream,
/// `file.txt:hidden`), and reserved device names (`CON`,
/// `NUL`, `COM1`, ... with any extension). Filenames with inner
/// spaces, glob characters, a leading dash, or newlines are
/// legitimate and pass.
pub fn validate_relative_path(path: &str) -> Result<PathBuf, String> {
    if path.is_empty() || path.len() > PATH_BYTE_LIMIT {
        return Err("Invalid file path".to_owned());
    }
    if path.contains('\0') || path.contains('\\') || path.starts_with('/') {
        return Err(format!("Invalid file path: {path}"));
    }
    /* A Windows drive prefix ("C:...") is absolute there even
     * though it parses as a relative path on Unix. */
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(format!("Invalid file path: {path}"));
    }
    let mut clean = PathBuf::new();
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(format!("Invalid file path: {path}"));
        }
        if segment.eq_ignore_ascii_case(".git") {
            return Err(format!("Invalid file path: {path}"));
        }
        if !windows_segment_ok(segment) {
            return Err(format!("Invalid file path: {path}"));
        }
        clean.push(segment);
    }
    /* Belt and braces: the rebuilt path has only normal
     * components by construction; assert it anyway. */
    if clean
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(format!("Invalid file path: {path}"));
    }
    Ok(clean)
}

/// Validates a stage/unstage path list: bounded, each path valid,
/// duplicates removed so one entry cannot be applied twice.
pub fn validate_paths(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() || paths.len() > PATHS_LIMIT {
        return Err("Invalid file path list".to_owned());
    }
    let mut clean: Vec<PathBuf> = Vec::with_capacity(paths.len());
    for path in paths {
        let validated = validate_relative_path(path)?;
        if !clean.contains(&validated) {
            clean.push(validated);
        }
    }
    Ok(clean)
}

/// Whether one path segment names itself on Windows too: no
/// trailing dot or space (both are stripped there, aliasing
/// another name), no colon (drive or alternate data stream),
/// and no reserved device stem, with or without an extension.
/// The plugin manifest validator carries the same rule for its
/// entry path; the two are kept in step by their tests.
fn windows_segment_ok(segment: &str) -> bool {
    if segment.ends_with('.') || segment.ends_with(' ') || segment.contains(':') {
        return false;
    }
    let stem = segment.split('.').next().unwrap_or(segment);
    let stem = stem.trim_end_matches(['.', ' ']);
    !matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}
