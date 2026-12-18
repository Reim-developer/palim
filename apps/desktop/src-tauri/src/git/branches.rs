//! Branch listing and explicit branch actions.
//!
//! Creating, switching, and deleting are separate commands
//! naming the branch. Switching uses a safe checkout: a
//! dirty file that would be overwritten refuses the switch
//! instead of being clobbered, and no stash is taken
//! implicitly to make the switch fit.

use std::path::Path;

use git2::BranchType;
use serde::Serialize;

use super::repository_at;
use super::status::{operation_name, short_id};

/// Most branches returned in one listing.
pub const BRANCH_LIMIT: usize = 500;

/// One branch, local or remote-tracking.
#[derive(Serialize)]
pub struct GitBranch {
    /// Short name (`main`, `origin/main`).
    pub name: String,
    /// Whether this is a remote-tracking branch.
    pub remote: bool,
    /// Whether HEAD points here.
    pub current: bool,
    /// Upstream short name for a local branch, when set.
    pub upstream: Option<String>,
    /// Short id of the branch tip.
    pub tip: String,
    /// Whether the tip is merged into HEAD. Deleting an
    /// unmerged branch loses its commits, so the panel
    /// warns and the backend refuses without explicit
    /// confirmation.
    pub merged: bool,
}

/// Branch listing outcome.
#[derive(Serialize)]
pub struct GitBranches {
    pub branches: Vec<GitBranch>,
    pub truncated: bool,
}

pub(super) fn validate_branch_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 255 || name.contains('\0') {
        return Err("Invalid branch name".to_owned());
    }
    match git2::Branch::name_is_valid(name) {
        Ok(true) => Ok(()),
        _ => Err(format!("{name:?} is not a valid branch name")),
    }
}

/// Lists local and remote-tracking branches, local first.
pub fn branches(root: &Path) -> Result<GitBranches, String> {
    let repository = repository_at(root)?;
    let mut result = Vec::new();
    let mut truncated = false;
    for kind in [BranchType::Local, BranchType::Remote] {
        let iter = repository
            .branches(Some(kind))
            .map_err(|error| error.message().to_owned())?;
        for entry in iter {
            let (branch, _) = entry.map_err(|error| error.message().to_owned())?;
            if result.len() >= BRANCH_LIMIT {
                truncated = true;
                break;
            }
            let Some(name) = branch
                .name()
                .map_err(|error| error.message().to_owned())?
                .map(str::to_owned)
            else {
                continue;
            };
            let upstream = if kind == BranchType::Local {
                branch
                    .upstream()
                    .ok()
                    .and_then(|upstream| upstream.name().ok().flatten().map(str::to_owned))
            } else {
                None
            };
            let tip_id = branch.get().target();
            let merged = match (tip_id, repository.head().ok().and_then(|h| h.target())) {
                (Some(tip), Some(head)) => {
                    tip == head
                        || repository
                            .merge_base(tip, head)
                            .is_ok_and(|base| base == tip)
                }
                _ => false,
            };
            result.push(GitBranch {
                name,
                remote: kind == BranchType::Remote,
                current: branch.is_head(),
                upstream,
                tip: tip_id.map_or_else(String::new, short_id),
                merged,
            });
        }
    }
    result.sort_by(|a, b| {
        a.remote
            .cmp(&b.remote)
            .then(b.current.cmp(&a.current))
            .then(a.name.cmp(&b.name))
    });
    Ok(GitBranches {
        branches: result,
        truncated,
    })
}

/// Creates a local branch at HEAD. Switching to it is a
/// separate explicit choice (`checkout`), never implied by
/// creating it.
pub fn create_branch(root: &Path, name: &str, checkout: bool) -> Result<GitBranch, String> {
    validate_branch_name(name)?;
    let repository = repository_at(root)?;
    let head = repository
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|_| "Create a first commit before branching".to_owned())?;
    if repository.find_branch(name, BranchType::Local).is_ok() {
        return Err(format!("Branch {name} already exists"));
    }
    let branch = repository
        .branch(name, &head, false)
        .map_err(|error| error.message().to_owned())?;
    let tip = short_id(head.id());
    drop(branch);
    if checkout {
        if let Err(error) = switch_branch(root, name) {
            /* Create-and-checkout is one action: a failed
             * checkout removes the branch it just created
             * instead of leaving a partial result the user
             * did not ask for. */
            let removed = repository_at(root).and_then(|repository| {
                let mut branch = repository
                    .find_branch(name, BranchType::Local)
                    .map_err(|e| e.message().to_owned())?;
                branch.delete().map_err(|e| e.message().to_owned())
            });
            return Err(match removed {
                Ok(()) => format!("{error}; branch {name} was not kept"),
                Err(remove_error) => {
                    format!("{error}; branch {name} was created but could not be removed: {remove_error}")
                }
            });
        }
    }
    Ok(GitBranch {
        name: name.to_owned(),
        remote: false,
        current: checkout,
        upstream: None,
        tip,
        merged: true,
    })
}

/// Switches HEAD to a local branch with a safe checkout.
/// Refused during another operation, and refused by
/// libgit2 when local changes would be overwritten; those
/// changes are never stashed or discarded implicitly.
pub fn switch_branch(root: &Path, name: &str) -> Result<(), String> {
    validate_branch_name(name)?;
    let repository = repository_at(root)?;
    if let Some(operation) = operation_name(&repository) {
        return Err(format!(
            "Finish the {operation} in progress before switching branches"
        ));
    }
    let branch = repository
        .find_branch(name, BranchType::Local)
        .map_err(|_| format!("Branch {name} does not exist"))?;
    if branch.is_head() {
        return Ok(());
    }
    let reference = branch.get();
    let refname = reference
        .name()
        .map_err(|error| error.message().to_owned())?
        .to_owned();
    let tree = reference
        .peel_to_tree()
        .map_err(|error| error.message().to_owned())?;
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.safe();
    repository
        .checkout_tree(tree.as_object(), Some(&mut checkout))
        .map_err(|error| {
            format!(
                "Switching to {name} would overwrite local changes: {}",
                error.message()
            )
        })?;
    repository
        .set_head(&refname)
        .map_err(|error| error.message().to_owned())
}

/// Deletes a local branch. The current branch and
/// remote-tracking branches are refused; deleting a remote
/// branch is a push with a delete refspec, which this panel
/// does not offer implicitly. A branch whose tip is not
/// merged into HEAD is refused unless `force_unmerged`
/// confirms losing its commits.
pub fn delete_branch(root: &Path, name: &str, force_unmerged: bool) -> Result<(), String> {
    validate_branch_name(name)?;
    let repository = repository_at(root)?;
    let mut branch = repository
        .find_branch(name, BranchType::Local)
        .map_err(|_| format!("Branch {name} does not exist"))?;
    if branch.is_head() {
        return Err(format!("{name} is the current branch"));
    }
    if !force_unmerged {
        let merged = match (
            branch.get().target(),
            repository.head().ok().and_then(|head| head.target()),
        ) {
            (Some(tip), Some(head)) => {
                tip == head
                    || repository
                        .merge_base(tip, head)
                        .is_ok_and(|base| base == tip)
            }
            _ => false,
        };
        if !merged {
            return Err(format!(
                "Branch {name} has commits not merged into the current branch; deleting it loses them"
            ));
        }
    }
    branch.delete().map_err(|error| error.message().to_owned())
}
