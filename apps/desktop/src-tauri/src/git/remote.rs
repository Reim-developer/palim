//! Explicit fetch and push over libgit2 transports.
//!
//! Nothing here runs on a timer or as a side effect: fetch
//! and push are their own commands naming the remote.
//! Credentials are supplied per action by the caller and
//! held only for that call -- never stored, never written
//! to repository config, and never echoed in errors or in
//! the remote listing (URLs are shown with any embedded
//! password redacted). Certificate verification is
//! libgit2's default and is never overridden.
//!
//! Transport availability depends on the build: SSH and
//! local-path remotes work everywhere; HTTPS uses OpenSSL
//! on non-Windows builds. An HTTPS remote on a Windows
//! build fails with libgit2's own protocol error rather
//! than silently downgrading.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use git2::{Cred, CredentialType, FetchOptions, PushOptions, RemoteCallbacks, Repository};
use serde::{Deserialize, Serialize};

use super::branches::validate_branch_name;
use super::open;

/// Credentials for one fetch or push, supplied explicitly
/// for that action only.
#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GitCredentials {
    /// No credentials: local remotes and public HTTPS.
    None,
    /// HTTPS username and password or access token.
    Https {
        /// Username.
        username: String,
        /// Password or token. Held only for this call.
        password: String,
    },
    /// SSH private key file, with an optional passphrase.
    SshKey {
        /// SSH username; the remote URL's user when absent.
        username: Option<String>,
        /// Path to the private key file.
        private_key_path: String,
        /// Key passphrase, when the key has one.
        passphrase: Option<String>,
    },
    /// The running SSH agent.
    SshAgent {
        /// SSH username; the remote URL's user when absent.
        username: Option<String>,
    },
}

/// One configured remote, with credentials redacted.
#[derive(Serialize)]
pub struct GitRemote {
    pub name: String,
    /// Fetch URL with any embedded password redacted.
    pub url: String,
    /// Push URL when it differs, redacted the same way.
    pub push_url: Option<String>,
}

/// Outcome of a fetch or push, in one line for the panel.
#[derive(Serialize)]
pub struct GitTransfer {
    pub remote: String,
    /// Branch pushed; `None` for a fetch.
    pub branch: Option<String>,
    /// One-line outcome for the panel.
    pub message: String,
}

fn repository_at(root: &Path) -> Result<Repository, String> {
    open(root)?.ok_or_else(|| "This folder is not in a Git repository".to_owned())
}

fn validate_remote_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 255
        || name.contains('\0')
        || name.starts_with('-')
        || name.chars().any(char::is_whitespace)
    {
        return Err("Invalid remote name".to_owned());
    }
    Ok(())
}

/// Redacts the password in a URL's userinfo and drops any
/// query string, which is where tokens hide. SCP-style SSH
/// addresses (`git@host:path`) carry no password and pass
/// through unchanged.
pub fn redact_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let Some((scheme, rest)) = without_query.split_once("://") else {
        return without_query.to_owned();
    };
    let Some((userinfo, host)) = rest.split_once('@') else {
        return without_query.to_owned();
    };
    if userinfo.contains(':') {
        format!("{scheme}://***@{host}")
    } else {
        without_query.to_owned()
    }
}

/// Lists configured remotes with redacted URLs.
pub fn remotes(root: &Path) -> Result<Vec<GitRemote>, String> {
    let repository = repository_at(root)?;
    let names = repository
        .remotes()
        .map_err(|error| error.message().to_owned())?;
    let mut result = Vec::new();
    for name in names.iter().flatten().flatten() {
        let remote = repository
            .find_remote(name)
            .map_err(|error| error.message().to_owned())?;
        result.push(GitRemote {
            name: name.to_owned(),
            url: remote.url().map_or_else(|_| String::new(), redact_url),
            push_url: remote.pushurl().ok().flatten().map(redact_url),
        });
    }
    result.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
}

fn callbacks(credentials: &GitCredentials) -> RemoteCallbacks<'_> {
    let mut callbacks = RemoteCallbacks::new();
    let attempts = Cell::new(0_usize);
    callbacks.credentials(move |_url, username_from_url, allowed| {
        /* One credential offer per action: retrying the same
         * secret against a refusing server only risks
         * account lockout. */
        attempts.set(attempts.get() + 1);
        if attempts.get() > 1 {
            return Err(git2::Error::from_str("credentials were refused"));
        }
        match credentials {
            GitCredentials::None => Err(git2::Error::from_str(
                "the remote requires credentials; supply them for this action",
            )),
            GitCredentials::Https { username, password } => {
                if allowed.contains(CredentialType::USER_PASS_PLAINTEXT) {
                    Cred::userpass_plaintext(username, password)
                } else {
                    Err(git2::Error::from_str(
                        "the remote does not accept username and password credentials",
                    ))
                }
            }
            GitCredentials::SshKey {
                username,
                private_key_path,
                passphrase,
            } => {
                if allowed.contains(CredentialType::SSH_KEY) {
                    let user = username.as_deref().or(username_from_url).unwrap_or("git");
                    Cred::ssh_key(
                        user,
                        None,
                        &PathBuf::from(private_key_path),
                        passphrase.as_deref(),
                    )
                } else {
                    Err(git2::Error::from_str(
                        "the remote does not accept SSH key credentials",
                    ))
                }
            }
            GitCredentials::SshAgent { username } => {
                if allowed.contains(CredentialType::SSH_KEY) {
                    let user = username.as_deref().or(username_from_url).unwrap_or("git");
                    Cred::ssh_key_from_agent(user)
                } else {
                    Err(git2::Error::from_str(
                        "the remote does not accept SSH agent credentials",
                    ))
                }
            }
        }
    });
    callbacks
}

/// Fetches from one named remote using its configured
/// refspecs. `prune` is explicit: stale remote-tracking
/// branches are deleted only when the caller asked.
pub fn fetch(
    root: &Path,
    remote_name: &str,
    prune: bool,
    credentials: &GitCredentials,
) -> Result<GitTransfer, String> {
    validate_remote_name(remote_name)?;
    let repository = repository_at(root)?;
    let mut remote = repository
        .find_remote(remote_name)
        .map_err(|_| format!("Remote {remote_name} is not configured"))?;
    let mut options = FetchOptions::new();
    options.remote_callbacks(callbacks(credentials));
    options.prune(if prune {
        git2::FetchPrune::On
    } else {
        git2::FetchPrune::Off
    });
    remote
        .fetch(&[] as &[&str], Some(&mut options), None)
        .map_err(|error| error.message().to_owned())?;
    Ok(GitTransfer {
        message: format!("Fetched {remote_name}"),
        remote: remote_name.to_owned(),
        branch: None,
    })
}

/// Pushes one local branch to the same-named branch on one
/// remote. Force is never used: a non-fast-forward push is
/// refused by the remote and reported. Setting the upstream
/// afterwards is a separate explicit choice.
pub fn push(
    root: &Path,
    remote_name: &str,
    branch: Option<&str>,
    set_upstream: bool,
    credentials: &GitCredentials,
) -> Result<GitTransfer, String> {
    validate_remote_name(remote_name)?;
    let repository = repository_at(root)?;
    let branch = match branch {
        Some(name) => name.to_owned(),
        None => repository
            .head()
            .ok()
            .filter(git2::Reference::is_branch)
            .and_then(|head| head.shorthand().ok().map(str::to_owned))
            .ok_or_else(|| "No current branch to push".to_owned())?,
    };
    validate_branch_name(&branch)?;
    if repository
        .find_branch(&branch, git2::BranchType::Local)
        .is_err()
    {
        return Err(format!("Branch {branch} does not exist"));
    }
    let mut remote = repository
        .find_remote(remote_name)
        .map_err(|_| format!("Remote {remote_name} is not configured"))?;
    let rejected = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let mut options = PushOptions::new();
    let mut push_callbacks = callbacks(credentials);
    let rejected_sink = std::rc::Rc::clone(&rejected);
    push_callbacks.push_update_reference(move |refname, status| {
        if let Some(status) = status {
            rejected_sink
                .borrow_mut()
                .push(format!("{refname}: {status}"));
        }
        Ok(())
    });
    options.remote_callbacks(push_callbacks);
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    remote
        .push(&[refspec.as_str()], Some(&mut options))
        .map_err(|error| error.message().to_owned())?;
    drop(options);
    let rejected = rejected.borrow().clone();
    if !rejected.is_empty() {
        return Err(format!("Push refused: {}", rejected.join("; ")));
    }
    if set_upstream {
        let mut local = repository
            .find_branch(&branch, git2::BranchType::Local)
            .map_err(|error| error.message().to_owned())?;
        local
            .set_upstream(Some(&format!("{remote_name}/{branch}")))
            .map_err(|error| error.message().to_owned())?;
    }
    Ok(GitTransfer {
        message: format!("Pushed {branch} to {remote_name}"),
        remote: remote_name.to_owned(),
        branch: Some(branch),
    })
}

#[cfg(test)]
mod tests {
    use super::redact_url;

    #[test]
    fn urls_are_redacted_before_display() {
        assert_eq!(
            redact_url("https://user:secret@example.com/repo.git"),
            "https://***@example.com/repo.git"
        );
        assert_eq!(
            redact_url("https://example.com/repo.git?token=secret"),
            "https://example.com/repo.git"
        );
        assert_eq!(
            redact_url("git@example.com:owner/repo.git"),
            "git@example.com:owner/repo.git"
        );
        assert_eq!(
            redact_url("ssh://git@example.com/repo.git"),
            "ssh://git@example.com/repo.git"
        );
        assert_eq!(redact_url("/srv/repos/app.git"), "/srv/repos/app.git");
    }
}
