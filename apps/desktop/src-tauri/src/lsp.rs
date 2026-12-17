//! Language-server client: Pyright for Python, vtsls for
//! JavaScript and TypeScript.
//!
//! Networking and subprocesses belong to the Rust backend, never
//! the webview (whose network process is evicted after load), so
//! the servers run here over stdio JSON-RPC with `Content-Length`
//! framing. Documents sync in full on open and on every edit;
//! code files are small next to the logs the piece table is built
//! for, and a size cap keeps a pathological file out of the
//! server instead of stalling edits. Positions cross this module
//! in editor columns (Unicode scalar counts); LSP speaks UTF-16
//! code units, and conversion happens here against the line text.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

/// Documents past this size stay out of the language server:
/// full-sync per keystroke would cost more than the analysis.
const MAX_SYNC_BYTES: usize = 4 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const COMPLETION_LIMIT: usize = 100;

/// Which server owns a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ServerKind {
    Pyright,
    Vtsls,
}

impl ServerKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Pyright => "Pyright",
            Self::Vtsls => "vtsls",
        }
    }

    const fn binary(self) -> &'static str {
        match self {
            Self::Pyright => "pyright-langserver",
            Self::Vtsls => "vtsls",
        }
    }

    const fn env_override(self) -> &'static str {
        match self {
            Self::Pyright => "PALIM_PYRIGHT_LANGSERVER",
            Self::Vtsls => "PALIM_VTSLS",
        }
    }

    fn install_hint(self) -> String {
        match self {
            Self::Pyright => format!(
                "{} not found on PATH; install it (npm install -g pyright) \
                 or set {}",
                self.binary(),
                self.env_override()
            ),
            Self::Vtsls => format!(
                "{} not found on PATH; install it \
                 (npm install -g @vtsls/language-server) or set {}",
                self.binary(),
                self.env_override()
            ),
        }
    }
}

/// LSP `languageId` and owning server for a path, if supported.
fn language_of(path: &Path) -> Option<(&'static str, ServerKind)> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "py" | "pyi" => Some(("python", ServerKind::Pyright)),
        "js" | "mjs" | "cjs" => Some(("javascript", ServerKind::Vtsls)),
        "jsx" => Some(("javascriptreact", ServerKind::Vtsls)),
        "ts" | "mts" | "cts" => Some(("typescript", ServerKind::Vtsls)),
        "tsx" => Some(("typescriptreact", ServerKind::Vtsls)),
        _ => None,
    }
}

/// Server state for the status bar. `state` is one of `ready`,
/// `starting`, `unavailable`, `unsupported`.
#[derive(Serialize, Clone)]
pub struct LspStatus {
    pub state: String,
    pub server: Option<String>,
    pub language: Option<String>,
    pub message: String,
}

impl LspStatus {
    fn unsupported() -> Self {
        Self {
            state: "unsupported".to_owned(),
            server: None,
            language: None,
            message: String::new(),
        }
    }
}

/// One diagnostic in editor columns.
#[derive(Serialize, Clone, Debug)]
pub struct LspDiagnostic {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    /// `error`, `warning`, or `info`.
    pub severity: String,
    pub message: String,
    pub source: Option<String>,
}

/// One completion candidate. `range` is the span the insert text
/// replaces, in editor columns on `line`, when the server gave a
/// text edit.
#[derive(Serialize, Clone)]
pub struct LspCompletion {
    pub label: String,
    pub detail: Option<String>,
    pub kind: Option<String>,
    pub insert_text: String,
    pub range: Option<LspRange>,
}

#[derive(Serialize, Clone)]
pub struct LspRange {
    pub line: usize,
    pub start_column: usize,
    pub end_column: usize,
}

/// Hover text, markdown as the server sent it.
#[derive(Serialize, Clone)]
pub struct LspHover {
    pub text: String,
}

/// One definition target in editor columns.
#[derive(Serialize, Clone)]
pub struct LspLocation {
    pub path: String,
    pub line: usize,
    pub column: usize,
}

/// A document snapshot handed to the manager for syncing.
pub struct Snapshot {
    pub path: PathBuf,
    pub text: String,
}

struct Server {
    kind: ServerKind,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    next_id: AtomicI64,
    pending: Mutex<HashMap<i64, std::sync::mpsc::Sender<Result<Value, String>>>>,
    diagnostics: Mutex<HashMap<String, Vec<Value>>>,
    diagnostics_version: AtomicU64,
    open_versions: Mutex<HashMap<String, i64>>,
}

impl Server {
    fn send(&self, message: &Value) -> Result<(), String> {
        let body = serde_json::to_vec(message).map_err(|error| error.to_string())?;
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| "language server stdin lock poisoned".to_owned())?;
        write!(stdin, "Content-Length: {}\r\n\r\n", body.len())
            .and_then(|()| stdin.write_all(&body))
            .and_then(|()| stdin.flush())
            .map_err(|error| format!("{} write failed: {error}", self.kind.label()))
    }

    fn notify(&self, method: &str, params: &Value) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn request(&self, method: &str, params: &Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, receiver) = std::sync::mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| "language server pending lock poisoned".to_owned())?
            .insert(id, sender);
        if let Err(error) = self.send(&json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params
        })) {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id);
            }
            return Err(error);
        }
        receiver.recv_timeout(REQUEST_TIMEOUT).unwrap_or_else(|_| {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&id);
            }
            Err(format!("{} did not answer {method}", self.kind.label()))
        })
    }

    fn is_alive(&self) -> bool {
        self.child
            .lock()
            .is_ok_and(|mut child| matches!(child.try_wait(), Ok(None)))
    }
}

/// Owns at most one server per language family, spawned lazily on
/// the first supported document.
#[derive(Default)]
pub struct LspManager {
    servers: Mutex<HashMap<ServerKind, Arc<Server>>>,
    failures: Mutex<HashMap<ServerKind, String>>,
    starting: Mutex<Vec<ServerKind>>,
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
    fn ensure(&self, kind: ServerKind, root: &Path) -> Result<Arc<Server>, String> {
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

    fn server_for(&self, path: &Path) -> Result<(Arc<Server>, &'static str), String> {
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

    fn position_request(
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

/// Nearest ancestor that looks like a project root, else the
/// file's directory. The server is rooted once, at first spawn.
fn project_root(path: &Path) -> PathBuf {
    let directory = path.parent().unwrap_or(path);
    let mut current = Some(directory);
    while let Some(candidate) = current {
        for marker in [
            "pyproject.toml",
            "setup.py",
            "package.json",
            "tsconfig.json",
            ".git",
        ] {
            if candidate.join(marker).exists() {
                return candidate.to_path_buf();
            }
        }
        current = candidate.parent();
    }
    directory.to_path_buf()
}

/// Finds the server binary: environment override, then the
/// project's `node_modules/.bin` walking up from the root, then
/// `PATH`. No download: a missing server is reported, not fetched
/// behind the user's back.
fn find_binary(kind: ServerKind, root: &Path) -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os(kind.env_override()) {
        let candidate = PathBuf::from(override_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{}.cmd", kind.binary()),
            format!("{}.exe", kind.binary()),
            kind.binary().to_owned(),
        ]
    } else {
        vec![kind.binary().to_owned()]
    };
    let mut current = Some(root);
    while let Some(candidate) = current {
        for name in &names {
            let local = candidate.join("node_modules").join(".bin").join(name);
            if local.is_file() {
                return Some(local);
            }
        }
        current = candidate.parent();
    }
    let path_var = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path_var) {
        for name in &names {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn spawn_server(kind: ServerKind, root: &Path) -> Result<Arc<Server>, String> {
    let binary = find_binary(kind, root).ok_or_else(|| kind.install_hint())?;
    let mut child = Command::new(&binary)
        .arg("--stdio")
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{} failed to start: {error}", kind.label()))?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| format!("{} has no stdin", kind.label()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{} has no stdout", kind.label()))?;
    let server = Arc::new(Server {
        kind,
        child: Mutex::new(child),
        stdin: Mutex::new(stdin),
        next_id: AtomicI64::new(0),
        pending: Mutex::new(HashMap::new()),
        diagnostics: Mutex::new(HashMap::new()),
        diagnostics_version: AtomicU64::new(0),
        open_versions: Mutex::new(HashMap::new()),
    });
    let reader_server = Arc::clone(&server);
    std::thread::spawn(move || read_loop(&reader_server, stdout));
    let root_uri = path_to_uri(root);
    server.request(
        "initialize",
        &json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }],
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
                "workspace": { "configuration": true },
                "textDocument": {
                    "synchronization": { "didSave": true },
                    "publishDiagnostics": { "relatedInformation": false },
                    "completion": {
                        "completionItem": {
                            "snippetSupport": false,
                            "documentationFormat": ["markdown", "plaintext"]
                        }
                    },
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "definition": { "linkSupport": true }
                }
            }
        }),
    )?;
    server.notify("initialized", &json!({}))?;
    server.notify(
        "workspace/didChangeConfiguration",
        &json!({ "settings": {} }),
    )?;
    Ok(server)
}

/// Reads framed messages until the server exits, dispatching
/// responses to waiters, storing published diagnostics, and
/// answering server-initiated requests with the minimum the
/// protocol requires.
fn read_loop(server: &Arc<Server>, stdout: std::process::ChildStdout) {
    let mut reader = BufReader::new(stdout);
    while let Some(message) = read_message(&mut reader) {
        let id = message.get("id").and_then(Value::as_i64);
        let method = message.get("method").and_then(Value::as_str);
        match (id, method) {
            (Some(id), Some(method)) => {
                /* Server-initiated request. */
                let result = match method {
                    "workspace/configuration" => {
                        let count = message
                            .get("params")
                            .and_then(|params| params.get("items"))
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len);
                        Value::Array(vec![Value::Null; count])
                    }
                    "workspace/applyEdit" => json!({ "applied": false }),
                    _ => Value::Null,
                };
                let _ = server.send(&json!({
                    "jsonrpc": "2.0", "id": id, "result": result
                }));
            }
            (Some(id), None) => {
                let sender = server
                    .pending
                    .lock()
                    .ok()
                    .and_then(|mut pending| pending.remove(&id));
                if let Some(sender) = sender {
                    let result = message.get("error").map_or_else(
                        || Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                        |error| {
                            Err(error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("language server error")
                                .to_owned())
                        },
                    );
                    let _ = sender.send(result);
                }
            }
            (None, Some("textDocument/publishDiagnostics")) => {
                if let Some(params) = message.get("params") {
                    if let (Some(uri), Some(items)) = (
                        params.get("uri").and_then(Value::as_str),
                        params.get("diagnostics").and_then(Value::as_array),
                    ) {
                        if let Ok(mut diagnostics) = server.diagnostics.lock() {
                            diagnostics.insert(uri.to_owned(), items.clone());
                        }
                        server.diagnostics_version.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
            _ => {}
        }
    }
    /* Server exited: fail every waiter instead of hanging. */
    if let Ok(mut pending) = server.pending.lock() {
        for (_, sender) in pending.drain() {
            let _ = sender.send(Err(format!("{} exited", server.kind.label())));
        }
    }
}

/// One `Content-Length` framed message, or `None` at EOF or on a
/// malformed header (the stream cannot resynchronize after one).
fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok();
            }
        }
    }
    let mut body = vec![0_u8; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// Editor column (scalar count) to LSP UTF-16 code units.
fn char_column_to_utf16(line: &str, column: usize) -> usize {
    line.chars().take(column).map(char::len_utf16).sum()
}

/// LSP UTF-16 code units to editor column, clamped to the line.
fn utf16_column_to_char(line: &str, utf16_column: usize) -> usize {
    let mut units = 0;
    for (index, ch) in line.chars().enumerate() {
        if units >= utf16_column {
            return index;
        }
        units += ch.len_utf16();
    }
    line.chars().count()
}

fn position_parts(value: Option<&Value>) -> Option<(usize, usize)> {
    let value = value?;
    let line = usize::try_from(value.get("line")?.as_u64()?).ok()?;
    let character = usize::try_from(value.get("character")?.as_u64()?).ok()?;
    Some((line, character))
}

fn normalize_diagnostic(
    diagnostic: &Value,
    line_text: &dyn Fn(usize) -> String,
) -> Option<LspDiagnostic> {
    let range = diagnostic.get("range")?;
    let (line, start) = position_parts(range.get("start"))?;
    let (end_line, end) = position_parts(range.get("end"))?;
    let severity = match diagnostic.get("severity").and_then(Value::as_u64) {
        Some(1) => "error",
        Some(2) => "warning",
        _ => "info",
    };
    let mut message = diagnostic
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(code) = diagnostic.get("code") {
        let code = match code {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if !code.is_empty() {
            message = format!("{message} ({code})");
        }
    }
    Some(LspDiagnostic {
        line,
        column: utf16_column_to_char(&line_text(line), start),
        end_line,
        end_column: utf16_column_to_char(&line_text(end_line), end),
        severity: severity.to_owned(),
        message,
        source: diagnostic
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

fn completion_kind(kind: Option<u64>) -> Option<String> {
    let label = match kind? {
        1 => "text",
        2 => "method",
        3 => "function",
        4 => "constructor",
        5 => "field",
        6 => "variable",
        7 => "class",
        8 => "interface",
        9 => "module",
        10 => "property",
        11 => "unit",
        12 => "value",
        13 => "enum",
        14 => "keyword",
        15 => "snippet",
        16 => "color",
        17 => "file",
        18 => "reference",
        19 => "folder",
        20 => "enum member",
        21 => "constant",
        22 => "struct",
        23 => "event",
        24 => "operator",
        25 => "type",
        _ => return None,
    };
    Some(label.to_owned())
}

fn normalize_completion(result: &Value, line_text: &str) -> Vec<LspCompletion> {
    let items = match result {
        Value::Array(items) => items.clone(),
        Value::Object(_) => result
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    items
        .iter()
        .take(COMPLETION_LIMIT)
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?.to_owned();
            let edit = item.get("textEdit");
            let insert_text = edit
                .and_then(|edit| edit.get("newText"))
                .and_then(Value::as_str)
                .or_else(|| item.get("insertText").and_then(Value::as_str))
                .unwrap_or(&label)
                .to_owned();
            let range = edit.and_then(|edit| {
                let range = edit.get("range").or_else(|| edit.get("insert"))?;
                let (line, start) = position_parts(range.get("start"))?;
                let (_, end) = position_parts(range.get("end"))?;
                Some(LspRange {
                    line,
                    start_column: utf16_column_to_char(line_text, start),
                    end_column: utf16_column_to_char(line_text, end),
                })
            });
            Some(LspCompletion {
                label,
                detail: item
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                kind: completion_kind(item.get("kind").and_then(Value::as_u64)),
                insert_text,
                range,
            })
        })
        .collect()
}

fn hover_text(contents: &Value) -> Option<String> {
    match contents {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let joined: Vec<String> = parts.iter().filter_map(hover_text).collect();
            (!joined.is_empty()).then(|| joined.join("\n\n"))
        }
        Value::Object(_) => {
            if let Some(value) = contents.get("value").and_then(Value::as_str) {
                /* MarkedString { language, value } renders as a
                 * fenced block in markdown hovers. */
                if let Some(language) = contents.get("language").and_then(Value::as_str) {
                    return Some(format!("```{language}\n{value}\n```"));
                }
                return Some(value.to_owned());
            }
            None
        }
        _ => None,
    }
}

fn normalize_hover(result: &Value) -> Option<LspHover> {
    let text = hover_text(result.get("contents")?)?;
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(LspHover { text })
}

fn normalize_locations(result: &Value) -> Vec<LspLocation> {
    let items: Vec<Value> = match result {
        Value::Array(items) => items.clone(),
        Value::Object(_) => vec![result.clone()],
        _ => Vec::new(),
    };
    items
        .iter()
        .filter_map(|item| {
            /* Location { uri, range } or LocationLink
             * { targetUri, targetSelectionRange }. */
            let uri = item
                .get("uri")
                .or_else(|| item.get("targetUri"))?
                .as_str()?;
            let range = item
                .get("range")
                .or_else(|| item.get("targetSelectionRange"))
                .or_else(|| item.get("targetRange"))?;
            let (line, character) = position_parts(range.get("start"))?;
            let path = uri_to_path(uri)?;
            /* Convert against the target line on disk; the
             * document may not be open yet. */
            let line_text = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.lines().nth(line).map(str::to_owned));
            Some(LspLocation {
                path: path.display().to_string(),
                line,
                /* Unreadable target: keep the raw column rather
                 * than clamping it to an empty line. */
                column: line_text.map_or(character, |text| utf16_column_to_char(&text, character)),
            })
        })
        .collect()
}

/// `file://` URI for a path, percent-encoding everything outside
/// the unreserved set plus `/` and the Windows drive colon.
fn path_to_uri(path: &Path) -> String {
    let text = path.display().to_string().replace('\\', "/");
    let mut uri = String::from("file://");
    if !text.starts_with('/') {
        uri.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                uri.push(byte as char);
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(uri, "%{byte:02X}");
            }
        }
    }
    uri
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    let text = String::from_utf8(decoded).ok()?;
    /* Windows URIs carry a leading slash before the drive. */
    let text = if text.len() > 2 && text.starts_with('/') && text.as_bytes()[2] == b':' {
        text[1..].to_owned()
    } else {
        text
    };
    Some(PathBuf::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_round_trip_with_spaces_and_unicode() {
        let path = Path::new("/home/user/my project/tiếng việt.py");
        let uri = path_to_uri(path);
        assert!(uri.starts_with("file:///home/user/my%20project/"));
        assert_eq!(uri_to_path(&uri).unwrap(), path);
        assert_eq!(
            uri_to_path("file:///C:/code/main.ts").unwrap(),
            PathBuf::from("C:/code/main.ts")
        );
    }

    #[test]
    fn utf16_columns_convert_both_ways() {
        /* The emoji is one scalar, two UTF-16 units. */
        let line = "a\u{1F600}b";
        assert_eq!(char_column_to_utf16(line, 2), 3);
        assert_eq!(utf16_column_to_char(line, 3), 2);
        assert_eq!(utf16_column_to_char(line, 99), 3);
        assert_eq!(char_column_to_utf16(line, 99), 4);
    }

    #[test]
    fn framed_messages_parse() {
        let body = br#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let framed = format!("Content-Length: {}\r\n\r\n", body.len());
        let mut input = framed.into_bytes();
        input.extend_from_slice(body);
        let mut reader = BufReader::new(&input[..]);
        let message = read_message(&mut reader).unwrap();
        assert_eq!(message["id"], 1);
        assert!(read_message(&mut reader).is_none());
    }

    #[test]
    fn diagnostics_and_completion_normalize() {
        let diagnostic = json!({
            "range": {
                "start": { "line": 0, "character": 3 },
                "end": { "line": 0, "character": 4 }
            },
            "severity": 1,
            "message": "undefined name",
            "source": "Pyright",
            "code": "reportUndefinedVariable"
        });
        let normalized = normalize_diagnostic(&diagnostic, &|_| "a\u{1F600}b".to_owned()).unwrap();
        assert_eq!(normalized.column, 2);
        assert_eq!(normalized.severity, "error");
        assert!(normalized.message.contains("reportUndefinedVariable"));

        let result = json!({ "items": [{
            "label": "append",
            "kind": 2,
            "detail": "(method) append",
            "textEdit": {
                "range": {
                    "start": { "line": 0, "character": 2 },
                    "end": { "line": 0, "character": 4 }
                },
                "newText": "append"
            }
        }]});
        let items = normalize_completion(&result, "xs.ap");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind.as_deref(), Some("method"));
        assert_eq!(items[0].range.as_ref().unwrap().start_column, 2);
    }

    #[test]
    fn hover_and_locations_normalize() {
        let hover = json!({ "contents": {
            "kind": "markdown", "value": "```python\ndef f() -> int\n```"
        }});
        assert!(normalize_hover(&hover).unwrap().text.contains("def f"));
        assert!(normalize_hover(&Value::Null).is_none());

        let location = json!([{
            "targetUri": "file:///nonexistent/main.py",
            "targetSelectionRange": {
                "start": { "line": 4, "character": 6 },
                "end": { "line": 4, "character": 7 }
            }
        }]);
        let locations = normalize_locations(&location);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].line, 4);
        assert_eq!(locations[0].column, 6);
    }

    #[test]
    fn languages_map_to_servers() {
        assert_eq!(
            language_of(Path::new("a.py")).unwrap().1,
            ServerKind::Pyright
        );
        assert_eq!(
            language_of(Path::new("a.tsx")).unwrap().0,
            "typescriptreact"
        );
        assert!(language_of(Path::new("a.rs")).is_none());
        assert!(language_of(Path::new("Makefile")).is_none());
    }

    /// Real-server round trip, opt-in because it needs the
    /// servers installed: set `PALIM_PYRIGHT_LANGSERVER` and
    /// `PALIM_VTSLS` to their binaries and run with
    /// `--ignored`.
    #[test]
    #[ignore = "needs pyright-langserver and vtsls installed"]
    fn real_servers_answer() {
        let root = std::env::temp_dir().join(format!("palim-lsp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        std::fs::write(root.join("package.json"), "{ \"name\": \"demo\" }").unwrap();

        let manager = LspManager::default();
        let python_path = root.join("main.py");
        let python_text = "def greet(name: str) -> str:\n    return f\"hi {name}\"\n\n\nmessage = greet(\"palim\")\nbad = undefined_name\nxs = [1, 2]\nxs.\n";
        std::fs::write(&python_path, python_text).unwrap();
        let snapshot = Snapshot {
            path: python_path.clone(),
            text: python_text.to_owned(),
        };
        manager.sync(&snapshot).unwrap();
        assert_eq!(manager.status(Some(&python_path)).state, "ready");
        /* Diagnostics publish asynchronously; poll briefly. */
        let mut diagnostics = Vec::new();
        for _ in 0..50 {
            diagnostics = manager.diagnostics(&python_path, &|line| {
                python_text.lines().nth(line).unwrap_or_default().to_owned()
            });
            if diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("undefined_name"))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("undefined_name")),
            "pyright diagnostics missing: {diagnostics:?}"
        );
        let hover = manager
            .hover(&snapshot, 4, 11, "message = greet(\"palim\")")
            .unwrap();
        assert!(
            hover.is_some_and(|hover| hover.text.contains("greet")),
            "pyright hover missing"
        );
        let definition = manager
            .definition(&snapshot, 4, 11, "message = greet(\"palim\")")
            .unwrap();
        assert_eq!(definition.len(), 1);
        assert_eq!(definition[0].line, 0);
        let completion = manager.completion(&snapshot, 7, 3, "xs.").unwrap();
        assert!(
            completion.iter().any(|item| item.label == "append"),
            "pyright completion missing append"
        );

        let ts_path = root.join("main.ts");
        let ts_text = "function greet(name: string): string {\n  return `hi ${name}`;\n}\nconst message: number = greet(\"palim\");\nconst xs = [1, 2];\nxs.\n";
        std::fs::write(&ts_path, ts_text).unwrap();
        let snapshot = Snapshot {
            path: ts_path.clone(),
            text: ts_text.to_owned(),
        };
        manager.sync(&snapshot).unwrap();
        assert_eq!(manager.status(Some(&ts_path)).state, "ready");
        let mut diagnostics = Vec::new();
        for _ in 0..50 {
            diagnostics = manager.diagnostics(&ts_path, &|line| {
                ts_text.lines().nth(line).unwrap_or_default().to_owned()
            });
            if !diagnostics.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("not assignable")),
            "vtsls diagnostics missing: {diagnostics:?}"
        );
        let definition = manager
            .definition(&snapshot, 3, 25, "const message: number = greet(\"palim\");")
            .unwrap();
        assert_eq!(definition.len(), 1);
        assert_eq!(definition[0].line, 0);
        let hover = manager
            .hover(&snapshot, 3, 25, "const message: number = greet(\"palim\");")
            .unwrap();
        assert!(
            hover.is_some_and(|hover| hover.text.contains("greet")),
            "vtsls hover missing"
        );
        let completion = manager.completion(&snapshot, 5, 3, "xs.").unwrap();
        assert!(
            completion.iter().any(|item| item.label == "push"),
            "vtsls completion missing push"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
