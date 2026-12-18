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

use git2::{Cred, CredentialType, FetchOptions, PushOptions, RemoteCallbacks};
use serde::{Deserialize, Serialize};

use super::branches::validate_branch_name;
use super::repository_at;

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

/// Redacts any userinfo in a remote address and drops any
/// query string, which is where tokens hide. The whole
/// userinfo goes, not only a `user:password` pair: a token
/// as the username (`https://token@host`), an encoded
/// colon (`user%3Apassword@host`), and extra `@` signs in
/// the password tail all leak under a colon check. The
/// authority ends at the first `/`, and userinfo ends at
/// its last `@`. SCP-style addresses (`git@host:path`)
/// keep the conventional `git` user and redact any other.
/// Local paths pass through.
pub fn redact_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    if let Some((scheme, rest)) = without_query.split_once("://") {
        let authority_end = rest.find('/').unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(authority_end);
        return authority.rfind('@').map_or_else(
            || without_query.to_owned(),
            |at| format!("{scheme}://***@{}", &authority[at + 1..]) + tail,
        );
    }
    /* No scheme: a local path, an SCP-style address, or a
     * bare userinfo address. A leading slash or a Windows
     * drive prefix is a path. */
    let bytes = without_query.as_bytes();
    if without_query.starts_with('/')
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
    {
        return without_query.to_owned();
    }
    let authority_end = without_query.find('/').unwrap_or(without_query.len());
    let (authority, tail) = without_query.split_at(authority_end);
    match authority.rfind('@') {
        Some(at) if &authority[..at] != "git" => format!("***@{}", &authority[at + 1..]) + tail,
        _ => without_query.to_owned(),
    }
}

/// The host a remote address names, for pinning
/// credentials to it. `None` for a local path.
fn url_host(url: &str) -> Option<String> {
    if let Some((_scheme, rest)) = url.split_once("://") {
        let authority = rest.split('/').next().unwrap_or(rest);
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = host_port
            .strip_prefix('[')
            .and_then(|rest| rest.split(']').next())
            .unwrap_or_else(|| host_port.split(':').next().unwrap_or(host_port));
        return (!host.is_empty()).then(|| host.to_ascii_lowercase());
    }
    /* SCP-style: user@host:path. */
    let (user_host, _path) = url.split_once(':')?;
    let host = user_host.rsplit('@').next()?;
    (user_host.contains('@') && !host.is_empty() && !host.contains('/'))
        .then(|| host.to_ascii_lowercase())
}

/// Whether credentials of this kind may be offered for
/// `url`: HTTPS passwords only over HTTPS (never cleartext
/// HTTP, never another scheme), SSH credentials only over
/// SSH spellings, and either only to the host the remote
/// was configured with, so a redirect or a rewritten URL
/// cannot harvest them for another host.
fn credentials_allowed(
    credentials: &GitCredentials,
    url: &str,
    expected_host: Option<&str>,
) -> bool {
    let scheme = url.split_once("://").map(|(scheme, _)| scheme);
    let scheme_ok = match credentials {
        GitCredentials::None => true,
        GitCredentials::Https { .. } => scheme == Some("https"),
        GitCredentials::SshKey { .. } | GitCredentials::SshAgent { .. } => {
            matches!(scheme, Some("ssh" | "git+ssh"))
                || (scheme.is_none() && url_host(url).is_some())
        }
    };
    if !scheme_ok {
        return false;
    }
    match (expected_host, url_host(url)) {
        (Some(expected), Some(actual)) => expected == actual,
        /* A local-path remote needs no credentials; if the
         * transport asks anyway, the answer is no. */
        (None, _) => matches!(credentials, GitCredentials::None),
        (Some(_), None) => false,
    }
}

/// Most remotes listed. A repository config can name
/// thousands; the panel shows the first hundred by name.
const REMOTE_LIMIT: usize = 100;
/// Longest remote name or URL shown.
const REMOTE_TEXT_LIMIT: usize = 4096;

/// One remote URL as shown: credentials redacted, then
/// capped at [`REMOTE_TEXT_LIMIT`] bytes. The cap cuts on a
/// character boundary: a multibyte character straddling the
/// byte limit is dropped whole with the tail, never sliced
/// through (slicing there panics, and a hostile or merely
/// long non-ASCII URL in repository config must not crash
/// the panel).
fn cap_remote_url(url: &str) -> String {
    let redacted = redact_url(url);
    if redacted.len() <= REMOTE_TEXT_LIMIT {
        return redacted;
    }
    let mut end = REMOTE_TEXT_LIMIT;
    while !redacted.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &redacted[..end])
}

/// Lists configured remotes with redacted URLs.
pub fn remotes(root: &Path) -> Result<Vec<GitRemote>, String> {
    let repository = repository_at(root)?;
    let names = repository
        .remotes()
        .map_err(|error| error.message().to_owned())?;
    let mut result = Vec::new();
    let mut names: Vec<&str> = names.iter().flatten().flatten().collect();
    names.sort_unstable();
    for name in names.into_iter().take(REMOTE_LIMIT) {
        if name.len() > REMOTE_TEXT_LIMIT {
            continue;
        }
        let remote = repository
            .find_remote(name)
            .map_err(|error| error.message().to_owned())?;
        result.push(GitRemote {
            name: name.to_owned(),
            url: remote.url().map_or_else(|_| String::new(), cap_remote_url),
            push_url: remote.pushurl().ok().flatten().map(cap_remote_url),
        });
    }
    Ok(result)
}

/// Transfer deadline: progress callbacks abort past it,
/// and libgit2's connect and inactivity timeouts cover
/// the phases with no progress to report.
const TRANSFER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(600);

fn arm_timeouts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        /* Global libgit2 settings, set once: 10s to
         * connect, 30s of server silence. */
        unsafe {
            let _ = git2::opts::set_server_connect_timeout_in_milliseconds(10_000);
            let _ = git2::opts::set_server_timeout_in_milliseconds(30_000);
        }
    });
}

fn callbacks(
    credentials: &GitCredentials,
    expected_host: Option<String>,
    deadline: std::time::Instant,
) -> RemoteCallbacks<'_> {
    let mut callbacks = RemoteCallbacks::new();
    let attempts = Cell::new(0_usize);
    callbacks.credentials(move |url, username_from_url, allowed| {
        if std::time::Instant::now() > deadline {
            return Err(git2::Error::from_str("the transfer timed out"));
        }
        if !credentials_allowed(credentials, url, expected_host.as_deref()) {
            return Err(git2::Error::from_str(
                "credentials are not offered for this address",
            ));
        }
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
    arm_timeouts();
    let deadline = std::time::Instant::now() + TRANSFER_DEADLINE;
    let expected_host = remote.url().ok().and_then(url_host);
    let mut fetch_callbacks = callbacks(credentials, expected_host, deadline);
    fetch_callbacks.transfer_progress(move |_progress| std::time::Instant::now() <= deadline);
    let mut options = FetchOptions::new();
    options.remote_callbacks(fetch_callbacks);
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
    arm_timeouts();
    let deadline = std::time::Instant::now() + TRANSFER_DEADLINE;
    let expected_host = remote
        .pushurl()
        .ok()
        .flatten()
        .or_else(|| remote.url().ok())
        .and_then(url_host);
    let mut push_callbacks = callbacks(credentials, expected_host, deadline);
    push_callbacks.sideband_progress(move |_data| std::time::Instant::now() <= deadline);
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
    /* The push already landed; a failed upstream setting
     * is reported as exactly that, never as a failed push
     * the user might retry into a non-fast-forward. */
    let mut message = format!("Pushed {branch} to {remote_name}");
    if set_upstream {
        let upstream = repository
            .find_branch(&branch, git2::BranchType::Local)
            .and_then(|mut local| local.set_upstream(Some(&format!("{remote_name}/{branch}"))));
        if let Err(error) = upstream {
            message = format!(
                "{message}, but setting the upstream failed: {}",
                error.message()
            );
        }
    }
    Ok(GitTransfer {
        message,
        remote: remote_name.to_owned(),
        branch: Some(branch),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        cap_remote_url, credentials_allowed, redact_url, GitCredentials, REMOTE_TEXT_LIMIT,
    };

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
        /* A token as the username, an encoded colon, and
         * an @ in the password tail all redact whole. */
        assert_eq!(
            redact_url("https://token-value@example.com/repo.git"),
            "https://***@example.com/repo.git"
        );
        assert_eq!(
            redact_url("https://user%3Apassword@example.com/repo.git"),
            "https://***@example.com/repo.git"
        );
        assert_eq!(
            redact_url("https://user:pa@ss@example.com/repo.git"),
            "https://***@example.com/repo.git"
        );
        assert_eq!(
            redact_url("user:password@example.com/repo.git"),
            "***@example.com/repo.git"
        );
        assert_eq!(
            redact_url("token-value@example.com:owner/repo.git"),
            "***@example.com:owner/repo.git"
        );
        assert_eq!(
            redact_url("ssh://git@example.com/repo.git"),
            "ssh://***@example.com/repo.git"
        );
        assert_eq!(redact_url("/srv/repos/app.git"), "/srv/repos/app.git");
    }

    #[test]
    fn credentials_are_pinned_to_scheme_and_host() {
        let https = GitCredentials::Https {
            username: "user".to_owned(),
            password: "secret".to_owned(),
        };
        assert!(credentials_allowed(
            &https,
            "https://example.com/repo.git",
            Some("example.com")
        ));
        /* Cleartext, another scheme, and another host all
         * refuse the password. */
        for url in [
            "http://example.com/repo.git",
            "ssh://example.com/repo.git",
            "https://evil.example.net/repo.git",
            "https://example.com.evil.example.net/repo.git",
        ] {
            assert!(
                !credentials_allowed(&https, url, Some("example.com")),
                "{url}"
            );
        }
        let agent = GitCredentials::SshAgent { username: None };
        assert!(credentials_allowed(
            &agent,
            "git@example.com:owner/repo.git",
            Some("example.com")
        ));
        assert!(!credentials_allowed(
            &agent,
            "https://example.com/repo.git",
            Some("example.com")
        ));
        assert!(!credentials_allowed(&https, "/srv/repos/app.git", None));
    }

    #[test]
    fn remote_url_cap_never_slices_a_multibyte_character() {
        /* A 2-, 3-, and 4-byte character each starting one
         * byte before the cap: the old byte slice panicked
         * on every one. The character is dropped whole. */
        for ch in ['\u{e9}', '\u{20ac}', '\u{1f600}'] {
            let prefix = "https://example.com/";
            let pad = REMOTE_TEXT_LIMIT - 1 - prefix.len();
            let url = format!("{prefix}{}{ch}{}", "a".repeat(pad), "b".repeat(64));
            assert!(url.len() > REMOTE_TEXT_LIMIT);
            assert!(!url.is_char_boundary(REMOTE_TEXT_LIMIT));
            let capped = cap_remote_url(&url);
            assert_eq!(capped, format!("{prefix}{}...", "a".repeat(pad)));
            assert!(capped.len() <= REMOTE_TEXT_LIMIT + 3);
        }
        /* A character ending exactly at the cap is kept. */
        let prefix = "https://example.com/";
        let pad = REMOTE_TEXT_LIMIT - 2 - prefix.len();
        let url = format!("{prefix}{}\u{e9}{}", "a".repeat(pad), "b".repeat(64));
        assert!(url.is_char_boundary(REMOTE_TEXT_LIMIT));
        assert_eq!(
            cap_remote_url(&url),
            format!("{prefix}{}\u{e9}...", "a".repeat(pad))
        );
        /* At or under the cap, and redaction, are unchanged. */
        assert_eq!(
            cap_remote_url("https://user:secret@example.com/repo.git"),
            "https://***@example.com/repo.git"
        );
        let exact = format!("https://example.com/{}", "a".repeat(REMOTE_TEXT_LIMIT - 20));
        assert_eq!(exact.len(), REMOTE_TEXT_LIMIT);
        assert_eq!(cap_remote_url(&exact), exact);
    }
}
