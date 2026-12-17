//! Settings files: one JSONC document per scope.
//!
//! User settings live in `~/.palim/settings.json` (`PALIM_HOME`
//! replaces `~/.palim` when set, for portable installs and tests).
//! Workspace settings live in `<workspace>/.palim/settings.json`;
//! the workspace root is the nearest ancestor of the open document
//! that already has one, or the document's own directory when none
//! does, so the file is only created where the user asks for it.
//! Workspace settings override user settings; parsing, schema
//! validation, and merging live in the frontend settings package,
//! this module owns paths and durable file replacement only.

use std::env;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;

use crate::journal::BaseFingerprint;
use crate::{Document, Error, Journal, PieceTable, Result};

/// Which settings document an operation addresses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsScope {
    /// `~/.palim/settings.json`, shared by every workspace.
    User,
    /// `<workspace>/.palim/settings.json`, one project only.
    Workspace,
}

impl SettingsScope {
    /// The label the frontend sends and receives.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Workspace => "workspace",
        }
    }

    /// Parses a frontend label.
    #[must_use]
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "user" => Some(Self::User),
            "workspace" => Some(Self::Workspace),
            _ => None,
        }
    }
}

/// One settings document as loaded from disk. A missing file loads
/// as empty text with `exists == false`; it is created only by
/// [`write_settings`] or [`ensure_settings`], never by loading.
#[derive(Clone, Debug)]
pub struct SettingsFile {
    /// The scope this document belongs to.
    pub scope: SettingsScope,
    /// Where the document lives (or would live).
    pub path: PathBuf,
    /// The document text; empty when the file does not exist.
    pub text: String,
    /// Whether the file exists on disk.
    pub exists: bool,
    /// Whether `text` includes journaled edits not yet saved.
    pub recovered: bool,
}

/// Both settings documents, user first.
#[derive(Clone, Debug)]
pub struct SettingsFiles {
    /// User settings.
    pub user: SettingsFile,
    /// Workspace settings.
    pub workspace: SettingsFile,
}

/// The document written when a settings file is first created.
/// JSONC: comments and trailing commas are part of the format.
pub const SETTINGS_TEMPLATE: &str = "{\n    // Palim settings (JSONC: comments and trailing commas allowed).\n    // Workspace settings override user settings.\n    \"editor\": {\n        \"tabSize\": 4,\n        \"insertSpaces\": true,\n    },\n    \"keyBindings\": [\n        // { \"command\": \"palette\", \"keys\": \"ctrl+k\" },\n    ],\n}\n";

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

/// The user settings path: `$PALIM_HOME/settings.json` when
/// `PALIM_HOME` is set, otherwise `~/.palim/settings.json`.
///
/// # Errors
///
/// Returns an I/O error when neither `PALIM_HOME` nor a home
/// directory (`HOME` or `USERPROFILE`) is available.
pub fn user_settings_path() -> Result<PathBuf> {
    if let Some(palim_home) = env::var_os("PALIM_HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(palim_home).join("settings.json"));
    }
    let home = home_dir().ok_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "no home directory for user settings (set PALIM_HOME)",
        ))
    })?;
    Ok(home.join(".palim").join("settings.json"))
}

/// The workspace settings path for a document hint.
///
/// The hint is normally the open document's path. Ancestors of its
/// directory are searched for an existing `.palim/settings.json`;
/// the nearest one wins. When none exists, the path is
/// `<document directory>/.palim/settings.json` (not created). A
/// hint that is itself a workspace settings file resolves to
/// itself, unless it is the user file: the user document is never
/// also the workspace document. Without a hint there is no
/// workspace; the proposed path stays relative and uncreated.
#[must_use]
pub fn workspace_settings_path(hint: Option<&Path>) -> PathBuf {
    let Some(hint) = hint else {
        return PathBuf::from(".palim").join("settings.json");
    };
    if user_settings_path().is_ok_and(|user| user == hint) {
        return PathBuf::from(".palim").join("settings.json");
    }
    if is_workspace_settings_path(hint) {
        return hint.to_path_buf();
    }
    let start = if hint.is_dir() {
        hint
    } else {
        hint.parent().unwrap_or_else(|| Path::new("."))
    };
    let user = user_settings_path().ok();
    for ancestor in start.ancestors() {
        let candidate = ancestor.join(".palim").join("settings.json");
        if candidate.is_file() && user.as_ref() != Some(&candidate) {
            return candidate;
        }
    }
    start.join(".palim").join("settings.json")
}

/// True for `<root>/.palim/settings.json` paths. The user file has
/// the same shape; callers compare against [`user_settings_path`]
/// first when the distinction matters.
#[must_use]
pub fn is_workspace_settings_path(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "settings.json")
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == ".palim")
}

fn load_file(scope: SettingsScope, path: PathBuf) -> Result<SettingsFile> {
    match fs::read_to_string(&path) {
        Ok(text) => {
            let (text, recovered) = recover_journaled(&path, text)?;
            Ok(SettingsFile {
                scope,
                text,
                path,
                exists: true,
                recovered,
            })
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            /* A journal without its file still holds unsaved
             * edits against an empty base; surface them as
             * recovered instead of claiming absence. */
            let (text, recovered) = recover_journaled(&path, String::new())?;
            Ok(SettingsFile {
                scope,
                path,
                text,
                exists: false,
                recovered,
            })
        }
        Err(error) => Err(Error::Io(error)),
    }
}

/// Unsaved settings edits are journaled like any document.
/// Loading replays that journal, so settings edited but not yet
/// saved still apply after a restart, exactly as reopening the
/// document would restore them. Replay is read-only: no journal
/// file is created for a settings document never edited.
fn recover_journaled(path: &Path, text: String) -> Result<(String, bool)> {
    let replay = Journal::replay(&Document::journal_path_for(path))?;
    if replay.transactions.is_empty() {
        return Ok((text, false));
    }
    let base = text_fingerprint(&text);
    if replay.base.as_ref().is_some_and(|journal| *journal != base) {
        return Ok((text, false));
    }
    let mut table = PieceTable::from_text(&text);
    let mut recovered = false;
    for edits in &replay.transactions {
        if !table.validate_transaction(edits) {
            break;
        }
        table.apply_transaction(edits);
        recovered = true;
    }
    Ok((table.text()?, recovered))
}

fn text_fingerprint(text: &str) -> BaseFingerprint {
    BaseFingerprint::of_text(
        text.len(),
        &text.as_bytes()[..text.len().min(64 * 1024)],
        &text.as_bytes()[text.len().saturating_sub(64 * 1024)..],
        "UTF-8",
    )
}

/// Loads both settings documents. Missing files load as empty;
/// nothing is created.
///
/// # Errors
///
/// Returns an I/O error when a settings file exists but cannot be
/// read, or when the user path cannot be resolved.
pub fn load_settings(workspace_hint: Option<&Path>) -> Result<SettingsFiles> {
    Ok(SettingsFiles {
        user: load_file(SettingsScope::User, user_settings_path()?)?,
        workspace: load_file(
            SettingsScope::Workspace,
            workspace_settings_path(workspace_hint),
        )?,
    })
}

fn settings_path(scope: SettingsScope, workspace_hint: Option<&Path>) -> Result<PathBuf> {
    match scope {
        SettingsScope::User => user_settings_path(),
        SettingsScope::Workspace => Ok(workspace_settings_path(workspace_hint)),
    }
}

/// Replaces a settings document atomically.
///
/// A temporary file in the same directory is written, flushed,
/// renamed over the target, and the directory is flushed, so a
/// crash leaves either the old or the new document, never a torn
/// one. Parent directories are created.
///
/// # Errors
///
/// Returns an I/O error when the path cannot be resolved or the
/// replacement fails.
pub fn write_settings(
    scope: SettingsScope,
    text: &str,
    workspace_hint: Option<&Path>,
) -> Result<SettingsFile> {
    let path = settings_path(scope, workspace_hint)?;
    write_atomically(&path, text)?;
    /* The written text supersedes any journaled edits; leaving
     * the journal would resurrect them on the next load. */
    let journal_path = Document::journal_path_for(&path);
    if journal_path.exists() {
        Journal::reset(&journal_path, &text_fingerprint(text))?;
    }
    Ok(SettingsFile {
        scope,
        path,
        text: text.to_owned(),
        exists: true,
        recovered: false,
    })
}

/// Creates a settings document from [`SETTINGS_TEMPLATE`] when it
/// does not exist, and returns its current content either way.
///
/// # Errors
///
/// Returns an I/O error when the document cannot be read or
/// created.
pub fn ensure_settings(
    scope: SettingsScope,
    workspace_hint: Option<&Path>,
) -> Result<SettingsFile> {
    let path = settings_path(scope, workspace_hint)?;
    let existing = load_file(scope, path)?;
    if existing.exists {
        return Ok(existing);
    }
    if existing.recovered {
        return write_settings(scope, &existing.text, workspace_hint);
    }
    write_settings(scope, SETTINGS_TEMPLATE, workspace_hint)
}

fn write_atomically(path: &Path, text: &str) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temporary_name = OsString::from(".settings.json.tmp-");
    temporary_name.push(process::id().to_string());
    let temporary = parent.join(temporary_name);
    let result = (|| -> io::Result<()> {
        let mut file = File::create(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        sync_directory(parent)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(Error::Io)
}

#[cfg(unix)]
fn sync_directory(parent: &Path) -> io::Result<()> {
    File::open(parent)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_parent: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let root = env::temp_dir().join(format!(
            "palim-settings-{label}-{}-{}",
            process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn workspace_path_searches_ancestors_then_falls_back() {
        let root = temp_root("search");
        let nested = root.join("a").join("b");
        fs::create_dir_all(&nested).unwrap();
        let document = nested.join("note.md");

        /* Nothing exists yet: the document directory is proposed,
         * and loading creates nothing. */
        let proposed = workspace_settings_path(Some(&document));
        assert_eq!(proposed, nested.join(".palim").join("settings.json"));
        assert!(!proposed.exists());

        /* An existing ancestor settings file wins. */
        let ancestor = root.join(".palim").join("settings.json");
        fs::create_dir_all(ancestor.parent().unwrap()).unwrap();
        fs::write(&ancestor, "{}").unwrap();
        assert_eq!(workspace_settings_path(Some(&document)), ancestor);
        assert_eq!(
            workspace_settings_path(Some(&ancestor)),
            ancestor,
            "a settings file hint resolves to itself"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_creates_directories_and_replaces_atomically() {
        let root = temp_root("write");
        let document = root.join("src").join("main.rs");
        fs::create_dir_all(document.parent().unwrap()).unwrap();

        let written = write_settings(
            SettingsScope::Workspace,
            "{ \"keyBindings\": [] }\n",
            Some(&document),
        )
        .unwrap();
        assert!(written.exists);
        assert_eq!(
            written.path,
            document
                .parent()
                .unwrap()
                .join(".palim")
                .join("settings.json")
        );
        assert_eq!(
            fs::read_to_string(&written.path).unwrap(),
            "{ \"keyBindings\": [] }\n"
        );

        let replaced = write_settings(SettingsScope::Workspace, "{}\n", Some(&document)).unwrap();
        assert_eq!(fs::read_to_string(&replaced.path).unwrap(), "{}\n");
        let leftovers: Vec<_> = fs::read_dir(replaced.path.parent().unwrap())
            .unwrap()
            .filter_map(std::result::Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "no temporary file survives");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_writes_the_template_once() {
        let root = temp_root("ensure");
        let document = root.join("note.md");
        let created = ensure_settings(SettingsScope::Workspace, Some(&document)).unwrap();
        assert_eq!(created.text, SETTINGS_TEMPLATE);
        fs::write(&created.path, "{ \"editor\": {} }\n").unwrap();
        let again = ensure_settings(SettingsScope::Workspace, Some(&document)).unwrap();
        assert_eq!(again.text, "{ \"editor\": {} }\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_recovers_unsaved_journaled_edits() {
        let root = temp_root("recover");
        let document = root.join("note.md");
        let written = write_settings(SettingsScope::Workspace, "{}\n", Some(&document)).unwrap();
        /* Edit the settings document without saving: the journal
         * holds the change, the file still holds {}. */
        let mut settings_document = Document::open(&written.path).unwrap();
        settings_document.insert(1, " \"keyBindings\": []").unwrap();
        drop(settings_document);
        assert_eq!(fs::read_to_string(&written.path).unwrap(), "{}\n");

        let files = load_settings(Some(&document)).unwrap();
        assert_eq!(files.workspace.text, "{ \"keyBindings\": []}\n");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scope_labels_round_trip() {
        for scope in [SettingsScope::User, SettingsScope::Workspace] {
            assert_eq!(SettingsScope::from_label(scope.label()), Some(scope));
        }
        assert_eq!(SettingsScope::from_label("global"), None);
    }
}
