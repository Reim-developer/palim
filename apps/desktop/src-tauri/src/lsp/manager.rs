use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::discovery::project_root;
use super::kind::{language_of, ServerKind};
use super::normalize::{char_column_to_utf16, normalize_completion, normalize_hover, path_to_uri};
use super::server::{spawn_server, Server};
use super::types::{LspCompletion, LspDiagnostic, LspHover, LspStatus, Snapshot};
use super::MAX_SYNC_BYTES;

/// Owns at most one server per language family, spawned lazily on
/// the first supported document.
#[derive(Default)]
pub struct LspManager {
    pub(super) servers: Mutex<HashMap<ServerKind, Arc<Server>>>,
    pub(super) failures: Mutex<HashMap<ServerKind, String>>,
    pub(super) starting: Mutex<Vec<ServerKind>>,
}

impl LspManager {
    pub fn status(&self, path: Option<&Path>) -> LspStatus {
        let Some(path) = path else {
            return LspStatus::unsupported();
        };
        let Some((language, kind)) = language_of(path) else {
            return LspStatus::unsupported();
        };
        let base = |state: &str, message: String| LspStatus {
            state: state.to_owned(),
            server: Some(kind.label().to_owned()),
            language: Some(language.to_owned()),
            message,
        };
        if let Ok(servers) = self.servers.lock() {
            if let Some(server) = servers.get(&kind) {
                if server.is_alive() {
                    return base("ready", String::new());
                }
                /* A spawned server that died restarts on
                 * the next request, so report starting (the
                 * state that lets a request through to
                 * respawn it) with the reason, not a plain
                 * "starting" that hides the crash. The
                 * recorded reason distinguishes a clean exit
                 * from a terminated session (malformed
                 * framing, a wedged input queue). */
                let reason = server
                    .dead_reason()
                    .unwrap_or_else(|| format!("{} exited", kind.label()));
                return base(
                    "starting",
                    format!("{reason}; restarting on the next request"),
                );
            }
        }
        if let Ok(failures) = self.failures.lock() {
            if let Some(message) = failures.get(&kind) {
                return base("unavailable", message.clone());
            }
        }
        if let Ok(starting) = self.starting.lock() {
            if starting.contains(&kind) {
                return base("starting", format!("{} starting", kind.label()));
            }
        }
        /* Not spawned yet: the first sync starts it. Report
         * starting rather than unavailable, which would claim a
         * failure that has not happened. */
        base("starting", format!("{} starting", kind.label()))
    }

    /// Spawns (or reuses) the server for `kind`, rooted at `root`.
    pub(super) fn ensure(&self, kind: ServerKind, root: &Path) -> Result<Arc<Server>, String> {
        {
            let servers = self
                .servers
                .lock()
                .map_err(|_| "language server lock poisoned".to_owned())?;
            if let Some(server) = servers.get(&kind) {
                if server.is_alive() {
                    return Ok(Arc::clone(server));
                }
            }
        }
        if let Ok(mut starting) = self.starting.lock() {
            if !starting.contains(&kind) {
                starting.push(kind);
            }
        }
        let spawned = spawn_server(kind, root);
        if let Ok(mut starting) = self.starting.lock() {
            starting.retain(|entry| *entry != kind);
        }
        match spawned {
            Ok(server) => {
                if let Ok(mut failures) = self.failures.lock() {
                    failures.remove(&kind);
                }
                self.servers
                    .lock()
                    .map_err(|_| "language server lock poisoned".to_owned())?
                    .insert(kind, Arc::clone(&server));
                Ok(server)
            }
            Err(message) => {
                if let Ok(mut failures) = self.failures.lock() {
                    failures.insert(kind, message.clone());
                }
                Err(message)
            }
        }
    }

    pub(super) fn server_for(&self, path: &Path) -> Result<(Arc<Server>, &'static str), String> {
        let (language, kind) =
            language_of(path).ok_or_else(|| "no language server for this file type".to_owned())?;
        let root = project_root(path);
        Ok((self.ensure(kind, &root)?, language))
    }

    /// Full-sync one document: `didOpen` first, `didChange` after.
    pub fn sync(&self, snapshot: &Snapshot) -> Result<(), String> {
        let Some((language, kind)) = language_of(&snapshot.path) else {
            return Ok(());
        };
        if snapshot.text.len() > MAX_SYNC_BYTES {
            return Err(format!(
                "{} skipped: document over {} MiB",
                kind.label(),
                MAX_SYNC_BYTES / (1024 * 1024)
            ));
        }
        let root = project_root(&snapshot.path);
        let server = self.ensure(kind, &root)?;
        let uri = path_to_uri(&snapshot.path);
        /* Unchanged text is not re-sent and does not bump
         * the version: every request syncs first, and a
         * version that moves without a text change would
         * invalidate versioned edits the server just
         * computed against that same text. */
        let fingerprint = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            snapshot.text.hash(&mut hasher);
            (hasher.finish(), snapshot.text.len())
        };
        let mut versions = server
            .open_versions
            .lock()
            .map_err(|_| "language server versions lock poisoned".to_owned())?;
        match versions.get_mut(&uri) {
            None => {
                versions.insert(uri.clone(), (1, fingerprint.0, fingerprint.1));
                drop(versions);
                server.notify(
                    "textDocument/didOpen",
                    &json!({ "textDocument": {
                        "uri": uri,
                        "languageId": language,
                        "version": 1,
                        "text": snapshot.text,
                    }}),
                )
            }
            Some((version, hash, len)) => {
                if (*hash, *len) == fingerprint {
                    return Ok(());
                }
                *version += 1;
                *hash = fingerprint.0;
                *len = fingerprint.1;
                let version = *version;
                drop(versions);
                server.notify(
                    "textDocument/didChange",
                    &json!({
                        "textDocument": { "uri": uri, "version": version },
                        "contentChanges": [{ "text": snapshot.text }],
                    }),
                )
            }
        }
    }

    /// The version `path` last synced at, across servers, or
    /// `None` when no server holds it open. Paths compare
    /// canonically: the edit's spelling and the document's
    /// may differ by symlink or `.` segments.
    pub fn open_version(&self, path: &Path) -> Option<i64> {
        let target = super::edit::canonical_path_key(path);
        let servers = self.servers.lock().ok()?;
        for server in servers.values() {
            let versions = server.open_versions.lock().ok()?;
            for (uri, (version, _, _)) in versions.iter() {
                if super::normalize::uri_to_path(uri)
                    .is_some_and(|synced| super::edit::canonical_path_key(&synced) == target)
                {
                    return Some(*version);
                }
            }
        }
        drop(servers);
        None
    }

    pub fn saved(&self, path: &Path) {
        if let Ok((server, _)) = self.server_for(path) {
            let _ = server.notify(
                "textDocument/didSave",
                &json!({ "textDocument": { "uri": path_to_uri(path) } }),
            );
        }
    }

    pub fn closed(&self, path: &Path) {
        let Some((_, kind)) = language_of(path) else {
            return;
        };
        let server = self
            .servers
            .lock()
            .ok()
            .and_then(|servers| servers.get(&kind).cloned());
        if let Some(server) = server {
            let uri = path_to_uri(path);
            if let Ok(mut versions) = server.open_versions.lock() {
                versions.remove(&uri);
            }
            if let Ok(mut diagnostics) = server.diagnostics.lock() {
                diagnostics.remove(&uri);
            }
            let _ = server.notify(
                "textDocument/didClose",
                &json!({ "textDocument": { "uri": uri } }),
            );
        }
    }

    /// Diagnostics for a document, converted to editor columns
    /// against `line_text` (the caller owns the document).
    pub fn diagnostics(
        &self,
        path: &Path,
        line_text: &dyn Fn(usize) -> String,
    ) -> Vec<LspDiagnostic> {
        let Some((_, kind)) = language_of(path) else {
            return Vec::new();
        };
        let server = self
            .servers
            .lock()
            .ok()
            .and_then(|servers| servers.get(&kind).cloned());
        let Some(server) = server else {
            return Vec::new();
        };
        /* Convert under the lock from the stored slice:
         * polling clones nothing. */
        server
            .diagnostics
            .lock()
            .ok()
            .and_then(|diagnostics| {
                diagnostics.get(&path_to_uri(path)).map(|stored| {
                    stored
                        .iter()
                        .map(|diagnostic| diagnostic.to_diagnostic(line_text))
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    pub(super) fn position_request(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
        method: &str,
        extra: &Value,
    ) -> Result<Value, String> {
        self.sync(snapshot)?;
        let (server, _) = self.server_for(&snapshot.path)?;
        let mut params = json!({
            "textDocument": { "uri": path_to_uri(&snapshot.path) },
            "position": {
                "line": line,
                "character": char_column_to_utf16(line_text, column),
            },
        });
        if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
            for (key, value) in extra {
                params.insert(key.clone(), value.clone());
            }
        }
        server.request(method, &params)
    }

    pub fn completion(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Vec<LspCompletion>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/completion",
            &json!({ "context": { "triggerKind": 1 } }),
        )?;
        Ok(normalize_completion(&result, line_text))
    }

    pub fn hover(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Option<LspHover>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/hover",
            &json!({}),
        )?;
        Ok(normalize_hover(&result))
    }
}
