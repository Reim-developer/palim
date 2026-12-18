//! Repository status: branch, upstream distance, and the
//! staged / unstaged / untracked file lists.

use std::path::Path;

use git2::{Repository, Status, StatusOptions};
use serde::Serialize;

use super::{open, STATUS_LIMIT};

/// One changed file. A file edited again after staging appears
/// once with both `staged` and `unstaged` set; the panel lists
/// it in both sections. Kinds are `added`, `modified`,
/// `deleted`, `renamed`, `typechange`, `untracked`, or
/// `conflicted`.
#[derive(Serialize)]
pub struct GitEntry {
    /// Repository-relative path, `/`-separated. Lossy when the
    /// real path is not valid UTF-8; `lossy_path` says so, and
    /// such entries cannot be staged or diffed from the panel
    /// because the exact bytes cannot cross to the frontend.
    pub path: String,
    pub lossy_path: bool,
    /// Previous path for a rename, when detected.
    pub old_path: Option<String>,
    pub staged: Option<&'static str>,
    pub unstaged: Option<&'static str>,
}

/// Status outcome. `state` is `ok` for a repository,
/// `not-repository` when the folder is in none, and
/// `unavailable` when Git cannot serve this folder at all (the
/// browser preview, a bare repository); `message` then says why
/// in one line. The remaining fields are meaningful only for
/// `ok`.
#[derive(Serialize)]
pub struct GitStatus {
    pub state: &'static str,
    pub message: String,
    /// Repository working-tree root, which may be above the
    /// workspace folder. Entry paths are relative to it.
    pub root: Option<String>,
    /// Branch name, or null on a detached HEAD.
    pub branch: Option<String>,
    /// Short commit id on a detached HEAD, else null.
    pub detached: Option<String>,
    /// True before the first commit; `branch` is the branch
    /// HEAD points at.
    pub unborn: bool,
    /// Upstream branch name (`origin/main`), when configured.
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    /// Operation in progress (`merge`, `rebase`, ...), when the
    /// repository is in the middle of one.
    pub operation: Option<&'static str>,
    pub entries: Vec<GitEntry>,
    /// True totals, including entries past the returned cap.
    pub staged_total: usize,
    pub unstaged_total: usize,
    pub untracked_total: usize,
    pub conflicted_total: usize,
    pub truncated: bool,
}

impl GitStatus {
    const fn plain(state: &'static str, message: String) -> Self {
        Self {
            state,
            message,
            root: None,
            branch: None,
            detached: None,
            unborn: false,
            upstream: None,
            ahead: 0,
            behind: 0,
            operation: None,
            entries: Vec::new(),
            staged_total: 0,
            unstaged_total: 0,
            untracked_total: 0,
            conflicted_total: 0,
            truncated: false,
        }
    }
}

/// Status of the repository containing `root`.
pub fn status(root: &Path) -> Result<GitStatus, String> {
    status_with_limit(root, STATUS_LIMIT)
}

pub(super) fn status_with_limit(root: &Path, limit: usize) -> Result<GitStatus, String> {
    let Some(repository) = open(root)? else {
        return Ok(GitStatus::plain("not-repository", String::new()));
    };
    let workdir = repository
        .workdir()
        .ok_or_else(|| "This repository has no working tree".to_owned())?;

    let mut result = GitStatus::plain("ok", String::new());
    result.root = Some(workdir.display().to_string());
    result.operation = operation_name(&repository);
    fill_head(&repository, &mut result);

    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        /* Refreshing the panel must not write the index. */
        .update_index(false);
    let statuses = repository
        .statuses(Some(&mut options))
        .map_err(|error| error.message().to_owned())?;

    for entry in statuses.iter() {
        let flags = entry.status();
        if flags.is_ignored() {
            continue;
        }
        let staged = staged_kind(flags);
        let unstaged = unstaged_kind(flags);
        if staged.is_none() && unstaged.is_none() {
            continue;
        }
        if staged.is_some() {
            result.staged_total += 1;
        }
        match unstaged {
            Some("untracked") => result.untracked_total += 1,
            Some(_) => result.unstaged_total += 1,
            None => {}
        }
        if flags.is_conflicted() {
            result.conflicted_total += 1;
        }
        if result.entries.len() >= limit {
            result.truncated = true;
            continue;
        }
        /* For a rename, libgit2 reports the entry under the old
         * path; the panel lists the file by its current name
         * and keeps the old name beside it. */
        let rename = entry
            .head_to_index()
            .filter(|delta| delta.status() == git2::Delta::Renamed);
        let (path, lossy_path, old_path) = rename.map_or_else(
            || {
                let path_bytes = entry.path_bytes();
                (
                    String::from_utf8_lossy(path_bytes).into_owned(),
                    std::str::from_utf8(path_bytes).is_err(),
                    None,
                )
            },
            |delta| {
                let new = delta.new_file().path();
                let old = delta.old_file().path();
                (
                    new.map_or_else(String::new, |path| {
                        path.to_string_lossy().replace('\\', "/")
                    }),
                    new.is_some_and(|path| path.to_str().is_none()),
                    old.map(|path| path.to_string_lossy().replace('\\', "/")),
                )
            },
        );
        result.entries.push(GitEntry {
            path,
            lossy_path,
            old_path,
            staged,
            unstaged,
        });
    }
    Ok(result)
}

fn staged_kind(flags: Status) -> Option<&'static str> {
    if flags.is_conflicted() {
        return Some("conflicted");
    }
    if flags.is_index_new() {
        Some("added")
    } else if flags.is_index_modified() {
        Some("modified")
    } else if flags.is_index_deleted() {
        Some("deleted")
    } else if flags.is_index_renamed() {
        Some("renamed")
    } else if flags.is_index_typechange() {
        Some("typechange")
    } else {
        None
    }
}

fn unstaged_kind(flags: Status) -> Option<&'static str> {
    if flags.is_conflicted() {
        return Some("conflicted");
    }
    if flags.is_wt_new() {
        Some("untracked")
    } else if flags.is_wt_modified() {
        Some("modified")
    } else if flags.is_wt_deleted() {
        Some("deleted")
    } else if flags.is_wt_renamed() {
        Some("renamed")
    } else if flags.is_wt_typechange() {
        Some("typechange")
    } else {
        None
    }
}

/// Branch, detached, unborn, upstream, and ahead/behind.
fn fill_head(repository: &Repository, result: &mut GitStatus) {
    match repository.head() {
        Ok(head) => {
            if head.is_branch() {
                result.branch = head.shorthand().ok().map(str::to_owned);
                fill_upstream(repository, &head, result);
            } else if let Some(target) = head.target() {
                result.detached = Some(short_id(target));
            }
        }
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
            result.unborn = true;
            result.branch = repository.find_reference("HEAD").ok().and_then(|head| {
                head.symbolic_target()
                    .ok()
                    .flatten()
                    .map(|target| target.trim_start_matches("refs/heads/").to_owned())
            });
        }
        Err(_) => {}
    }
}

fn fill_upstream(repository: &Repository, head: &git2::Reference<'_>, result: &mut GitStatus) {
    let Ok(branch_name) = head.shorthand() else {
        return;
    };
    let Ok(branch) = repository.find_branch(branch_name, git2::BranchType::Local) else {
        return;
    };
    let Ok(upstream) = branch.upstream() else {
        return;
    };
    result.upstream = upstream.get().shorthand().ok().map(str::to_owned);
    if let (Some(local), Some(remote)) = (head.target(), upstream.get().target()) {
        if let Ok((ahead, behind)) = repository.graph_ahead_behind(local, remote) {
            result.ahead = ahead;
            result.behind = behind;
        }
    }
}

/// The operation in progress, named for the panel. `None` is a
/// clean repository state.
pub(super) fn operation_name(repository: &Repository) -> Option<&'static str> {
    use git2::RepositoryState as State;
    match repository.state() {
        State::Clean => None,
        State::Merge => Some("merge"),
        State::Revert | State::RevertSequence => Some("revert"),
        State::CherryPick | State::CherryPickSequence => Some("cherry-pick"),
        State::Bisect => Some("bisect"),
        State::Rebase
        | State::RebaseInteractive
        | State::RebaseMerge
        | State::ApplyMailbox
        | State::ApplyMailboxOrRebase => Some("rebase"),
    }
}

pub(super) fn short_id(id: git2::Oid) -> String {
    id.to_string().chars().take(7).collect()
}
