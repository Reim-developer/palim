use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::discovery::find_binary;
use super::kind::ServerKind;
use super::normalize::path_to_uri;
use super::REQUEST_TIMEOUT;

pub(super) struct Server {
    pub(super) kind: ServerKind,
    pub(super) child: Mutex<Child>,
    pub(super) stdin: Mutex<ChildStdin>,
    pub(super) next_id: AtomicI64,
    pub(super) pending: Mutex<HashMap<i64, std::sync::mpsc::Sender<Result<Value, String>>>>,
    pub(super) diagnostics: Mutex<HashMap<String, Vec<Value>>>,
    pub(super) diagnostics_version: AtomicU64,
    pub(super) open_versions: Mutex<HashMap<String, i64>>,
}

impl Server {
    pub(super) fn send(&self, message: &Value) -> Result<(), String> {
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

    pub(super) fn notify(&self, method: &str, params: &Value) -> Result<(), String> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    pub(super) fn request(&self, method: &str, params: &Value) -> Result<Value, String> {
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

    pub(super) fn is_alive(&self) -> bool {
        self.child
            .lock()
            .is_ok_and(|mut child| matches!(child.try_wait(), Ok(None)))
    }
}

pub(super) fn spawn_server(kind: ServerKind, root: &Path) -> Result<Arc<Server>, String> {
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
pub(super) fn read_loop(server: &Arc<Server>, stdout: std::process::ChildStdout) {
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
/// Largest framed message accepted. A language server is a
/// subprocess, not a trusted peer: an unbounded `Content-Length`
/// or header line must not allocate without limit.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: u64 = 8 * 1024;
const MAX_HEADERS: usize = 64;

pub(super) fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length: Option<usize> = None;
    let mut headers = 0_usize;
    loop {
        headers += 1;
        if headers > MAX_HEADERS {
            return None;
        }
        let mut line = String::new();
        if reader
            .by_ref()
            .take(MAX_HEADER_LINE_BYTES)
            .read_line(&mut line)
            .ok()?
            == 0
        {
            return None;
        }
        if line.len() as u64 >= MAX_HEADER_LINE_BYTES && !line.ends_with('\n') {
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
    let length = length.filter(|length| *length <= MAX_MESSAGE_BYTES)?;
    let mut body = vec![0_u8; length];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}
