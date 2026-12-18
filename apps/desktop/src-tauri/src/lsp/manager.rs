use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::discovery::project_root;
use super::kind::{language_of, ServerKind};
use super::normalize::{
    char_column_to_utf16, normalize_completion, normalize_diagnostic, normalize_hover,
    normalize_locations, path_to_uri,
};
use super::server::{spawn_server, Server};
use super::types::{LspCompletion, LspDiagnostic, LspHover, LspLocation, LspStatus, Snapshot};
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
            if servers.get(&kind).is_some_and(|server| server.is_alive()) {
                return base("ready", String::new());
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
        let mut versions = server
            .open_versions
            .lock()
            .map_err(|_| "language server versions lock poisoned".to_owned())?;
        match versions.get_mut(&uri) {
            None => {
                versions.insert(uri.clone(), 1);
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
            Some(version) => {
                *version += 1;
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
        let raw = server
            .diagnostics
            .lock()
            .ok()
            .and_then(|diagnostics| diagnostics.get(&path_to_uri(path)).cloned())
            .unwrap_or_default();
        raw.iter()
            .filter_map(|diagnostic| normalize_diagnostic(diagnostic, line_text))
            .collect()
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

    pub fn definition(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Vec<LspLocation>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/definition",
            &json!({}),
        )?;
        Ok(normalize_locations(&result))
    }
}
