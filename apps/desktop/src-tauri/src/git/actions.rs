//! Explicit mutations: stage, unstage, commit. Nothing here
//! runs without its own command naming the paths or the message.

use std::path::Path;

use git2::{IndexEntry, IndexTime};
use serde::Serialize;

use super::status::{operation_name, short_id};
use super::{repository_at, validate_paths, GitCommit, MESSAGE_CHAR_LIMIT};

/// What a mutation did, for the panel to report in one line.
#[derive(Serialize)]
pub struct GitAction {
    pub paths: usize,
}

/// Stages each named path: a file present in the working tree
/// is added to the index, a missing one is staged as a deletion.
/// Ignored files are refused -- the panel never lists them, and
/// force-adding one must not happen through a stray path. The
/// index is written once, after every path applied, so a failure
/// partway leaves the on-disk index untouched.
pub fn stage(root: &Path, paths: &[String]) -> Result<GitAction, String> {
    let paths = validate_paths(paths)?;
    let repository = repository_at(root)?;
    let workdir = repository
        .workdir()
        .ok_or_else(|| "This repository has no working tree".to_owned())?
        .to_path_buf();
    let mut index = repository
        .index()
        .map_err(|error| error.message().to_owned())?;

    for path in &paths {
        let on_disk = workdir.join(path);
        match std::fs::symlink_metadata(&on_disk) {
            Ok(metadata) if metadata.is_dir() => {
                /* A directory here is a submodule or a mistake;
                 * staging a folder's contents is not an action
                 * this panel offers. */
                if index.get_path(path, 0).is_none() {
                    return Err(format!(
                        "{} is a folder; stage its files individually",
                        path.display()
                    ));
                }
                index
                    .add_path(path)
                    .map_err(|error| error.message().to_owned())?;
            }
            Ok(_) => {
                if index.get_path(path, 0).is_none() {
                    let status = repository
                        .status_file(path)
                        .map_err(|error| error.message().to_owned())?;
                    if status.is_ignored() {
                        return Err(format!("{} is ignored by Git", path.display()));
                    }
                }
                index
                    .add_path(path)
                    .map_err(|error| error.message().to_owned())?;
            }
            Err(_) => {
                if index.get_path(path, 0).is_none() {
                    return Err(format!("{} is not in the index or on disk", path.display()));
                }
                index
                    .remove_path(path)
                    .map_err(|error| error.message().to_owned())?;
            }
        }
    }
    index.write().map_err(|error| error.message().to_owned())?;
    Ok(GitAction { paths: paths.len() })
}

/// Unstages each named path by restoring its index entry from
/// HEAD, or removing it when HEAD has no such path (a newly
/// added file, or any file before the first commit). Done entry
/// by entry instead of a pathspec reset, so glob characters in
/// a filename cannot unstage their neighbors.
pub fn unstage(root: &Path, paths: &[String]) -> Result<GitAction, String> {
    let paths = validate_paths(paths)?;
    let repository = repository_at(root)?;
    let head_tree = match repository.head() {
        Ok(head) => Some(
            head.peel_to_tree()
                .map_err(|error| error.message().to_owned())?,
        ),
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
        Err(error) => return Err(error.message().to_owned()),
    };
    let mut index = repository
        .index()
        .map_err(|error| error.message().to_owned())?;

    for path in &paths {
        if (1..=3).any(|stage| index.get_path(path, stage).is_some()) {
            return Err(format!(
                "{} has merge conflicts; resolve them before unstaging",
                path.display()
            ));
        }
        let _ = index.remove_path(path);
        if let Some(tree) = &head_tree {
            if let Ok(entry) = tree.get_path(path) {
                index
                    .add(&index_entry(path, entry.id(), entry.filemode()))
                    .map_err(|error| error.message().to_owned())?;
            }
        }
    }
    index.write().map_err(|error| error.message().to_owned())?;
    Ok(GitAction { paths: paths.len() })
}

fn index_entry(path: &Path, id: git2::Oid, filemode: i32) -> IndexEntry {
    let path_bytes = path_to_bytes(path);
    #[allow(clippy::cast_possible_truncation)] // Capped by the min below.
    let flags = path_bytes.len().min(0x0fff) as u16;
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        #[allow(clippy::cast_sign_loss)] // Tree file modes are positive.
        mode: filemode as u32,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags,
        flags_extended: 0,
        path: path_bytes,
    }
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().replace('\\', "/").into_bytes()
}

/// Commits exactly what is staged, with the message as written.
/// Nothing is staged implicitly. Refused when nothing is staged,
/// when the index still has conflicts, when another operation
/// (rebase, cherry-pick, ...) is in progress, or when no Git
/// identity is configured. A merge in progress commits with both
/// parents and clears the merge state. Hooks do not run:
/// libgit2 never executes repository code.
pub fn commit(root: &Path, message: &str) -> Result<GitCommit, String> {
    /* The message is committed as written; only a message
     * with nothing but whitespace is refused, never
     * silently rewritten into a different one. */
    if message.trim().is_empty() {
        return Err("Write a commit message first".to_owned());
    }
    if message.chars().count() > MESSAGE_CHAR_LIMIT || message.contains('\0') {
        return Err("The commit message is too long".to_owned());
    }
    let repository = repository_at(root)?;

    let operation = operation_name(&repository);
    if let Some(operation) = operation {
        if operation != "merge" {
            return Err(format!(
                "Finish the {operation} in progress before committing"
            ));
        }
    }

    let mut index = repository
        .index()
        .map_err(|error| error.message().to_owned())?;
    if index.has_conflicts() {
        return Err("Resolve the merge conflicts before committing".to_owned());
    }
    let tree_id = index
        .write_tree()
        .map_err(|error| error.message().to_owned())?;

    let head_commit = match repository.head() {
        Ok(head) => Some(
            head.peel_to_commit()
                .map_err(|error| error.message().to_owned())?,
        ),
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
        Err(error) => return Err(error.message().to_owned()),
    };
    let nothing_staged = head_commit
        .as_ref()
        .map_or_else(|| index.is_empty(), |head| head.tree_id() == tree_id);
    if nothing_staged && operation.is_none() {
        return Err("Nothing is staged to commit".to_owned());
    }

    let signature = repository
        .signature()
        .map_err(|_| "Set user.name and user.email in your Git config to commit".to_owned())?;
    let tree = repository
        .find_tree(tree_id)
        .map_err(|error| error.message().to_owned())?;

    let mut parents: Vec<git2::Commit<'_>> = Vec::new();
    if let Some(head) = head_commit {
        parents.push(head);
    }
    if operation == Some("merge") {
        let merge_head = repository
            .find_reference("MERGE_HEAD")
            .and_then(|reference| {
                reference
                    .target()
                    .ok_or_else(|| git2::Error::from_str("MERGE_HEAD has no target"))
            })
            .and_then(|id| repository.find_commit(id))
            .map_err(|error| error.message().to_owned())?;
        parents.push(merge_head);
    }
    let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
    let message = if message.ends_with('\n') {
        message.to_owned()
    } else {
        format!("{message}\n")
    };
    let id = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            &message,
            &tree,
            &parent_refs,
        )
        .map_err(|error| error.message().to_owned())?;
    if operation == Some("merge") {
        repository
            .cleanup_state()
            .map_err(|error| error.message().to_owned())?;
    }
    Ok(GitCommit {
        short_id: short_id(id),
        id: id.to_string(),
    })
}
