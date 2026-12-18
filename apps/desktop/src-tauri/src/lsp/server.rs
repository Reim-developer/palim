use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::discovery::find_binary;
use super::kind::ServerKind;
use super::normalize::path_to_uri;
use super::reader::DiagnosticsStore;
use super::REQUEST_TIMEOUT;

pub(super) struct Server {
    pub(super) kind: ServerKind,
    pub(super) child: Mutex<Child>,
    pub(super) stdin: Mutex<ChildStdin>,
    pub(super) next_id: AtomicI64,
    pub(super) pending: Mutex<HashMap<i64, std::sync::mpsc::Sender<Result<Value, String>>>>,
    pub(super) diagnostics: Mutex<DiagnosticsStore>,
    pub(super) diagnostics_version: AtomicU64,
    /// Synced document versions by URI, with a hash of the
    /// synced text so an unchanged re-sync neither bumps
    /// the version nor re-sends the document.
    pub(super) open_versions: Mutex<HashMap<String, (i64, u64, usize)>>,
    /// Server-initiated `workspace/applyEdit` state. An edit
    /// is only accepted while a command thread is actively
    /// waiting for one (`waiting`); unsolicited edits are
    /// refused immediately and never stored, so a later
    /// command cannot pick up a stale edit meant for
    /// nobody. One at a time: the reader thread blocks on
    /// the answer, which keeps later messages in order.
    pub(super) apply_slot: Mutex<ApplySlot>,
    /// Serializes requests that accept apply-edits, so at
    /// most one waiter exists per server and every accepted
    /// edit is attributed to the command that asked for it.
    pub(super) apply_lock: Mutex<()>,
}

#[derive(Default)]
pub(super) struct ApplySlot {
    pub(super) waiting: bool,
    pub(super) pending: Option<(Value, std::sync::mpsc::Sender<Result<(), String>>)>,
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

    /// A request whose handling may send `workspace/applyEdit`
    /// back at us (executing a code-action command). The
    /// waiter registers before the request is sent and
    /// unregisters on every exit path, answering any edit
    /// still pending with a refusal: an apply-edit that
    /// arrives with no waiter, or after the waiter left, is
    /// answered `applied: false` promptly and is never
    /// stored for a later command to pick up. While
    /// waiting, each apply-edit is handed to `apply` on this
    /// thread and answered with its outcome, so the server
    /// only hears `applied: true` for edits that landed.
    pub(super) fn request_with_apply_edit(
        &self,
        method: &str,
        params: &Value,
        apply: &mut dyn FnMut(&Value) -> Result<(), String>,
    ) -> Result<Value, String> {
        let _serialized = self
            .apply_lock
            .lock()
            .map_err(|_| "language server apply lock poisoned".to_owned())?;
        let waiter = ApplyWaiter::register(self);
        let result = self.request_with_apply_edit_inner(method, params, apply);
        drop(waiter);
        result
    }

    fn request_with_apply_edit_inner(
        &self,
        method: &str,
        params: &Value,
        apply: &mut dyn FnMut(&Value) -> Result<(), String>,
    ) -> Result<Value, String> {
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
        let deadline = std::time::Instant::now() + REQUEST_TIMEOUT;
        let mut apply_error: Option<String> = None;
        loop {
            match receiver.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => {
                    /* Drain an edit that arrived just before
                     * the response: it was solicited by this
                     * command, and leaving it pending would
                     * answer it with a refusal for no reason
                     * other than message ordering. */
                    self.drain_pending_apply(apply, &mut apply_error);
                    if let Some(error) = apply_error {
                        return Err(error);
                    }
                    return result;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!("{} exited", self.kind.label()));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.drain_pending_apply(apply, &mut apply_error);
            if std::time::Instant::now() >= deadline {
                if let Ok(mut pending) = self.pending.lock() {
                    pending.remove(&id);
                }
                return Err(apply_error
                    .unwrap_or_else(|| format!("{} did not answer {method}", self.kind.label())));
            }
        }
    }

    fn drain_pending_apply(
        &self,
        apply: &mut dyn FnMut(&Value) -> Result<(), String>,
        apply_error: &mut Option<String>,
    ) {
        let waiting = self
            .apply_slot
            .lock()
            .ok()
            .and_then(|mut slot| slot.pending.take());
        if let Some((edit, answer)) = waiting {
            let outcome = apply(&edit);
            if let Err(error) = &outcome {
                apply_error.get_or_insert_with(|| error.clone());
            }
            let _ = answer.send(outcome);
        }
    }

    pub(super) fn is_alive(&self) -> bool {
        self.child
            .lock()
            .is_ok_and(|mut child| matches!(child.try_wait(), Ok(None)))
    }
}

/// Registration of the one thread currently accepting
/// server apply-edits. Dropping it unregisters and refuses
/// any edit still pending, so the reader thread is never
/// left waiting on a command that already finished, and a
/// stale edit can never be picked up by the next command.
struct ApplyWaiter<'a> {
    server: &'a Server,
}

impl<'a> ApplyWaiter<'a> {
    fn register(server: &'a Server) -> Self {
        if let Ok(mut slot) = server.apply_slot.lock() {
            slot.waiting = true;
        }
        Self { server }
    }
}

impl Drop for ApplyWaiter<'_> {
    fn drop(&mut self) {
        let pending = self.server.apply_slot.lock().ok().and_then(|mut slot| {
            slot.waiting = false;
            slot.pending.take()
        });
        if let Some((_edit, answer)) = pending {
            let _ = answer.send(Err(
                "the command that requested this edit already finished".to_owned()
            ));
        }
    }
}

/// What the client supports. Anything not listed here is
/// not implemented, and servers must not send it.
fn client_capabilities() -> Value {
    json!({
                "general": { "positionEncodings": ["utf-16"] },
                "workspace": {
                    "configuration": true,
                    "applyEdit": true,
                    "workspaceEdit": {
                        "documentChanges": true,
                        "resourceOperations": [],
                        "failureHandling": "abort",
                        "normalizesLineEndings": true
                    },
                    "executeCommand": { "dynamicRegistration": false }
                },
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
                    "definition": { "linkSupport": true },
                    "references": { "dynamicRegistration": false },
                    "rename": {
                        "dynamicRegistration": false,
                        "prepareSupport": true,
                        "prepareSupportDefaultBehavior": 1,
                        "honorsChangeAnnotations": false
                    },
                    "codeAction": {
                        "dynamicRegistration": false,
                        "isPreferredSupport": true,
                        "disabledSupport": true,
                        "dataSupport": true,
                        "resolveSupport": { "properties": ["edit"] },
                        "codeActionLiteralSupport": {
                            "codeActionKind": {
                                "valueSet": [
                                    "", "quickfix", "refactor",
                                    "refactor.extract", "refactor.inline",
                                    "refactor.rewrite", "source",
                                    "source.organizeImports",
                                    "source.fixAll"
                                ]
                            }
                        }
                    },
                    "signatureHelp": {
                        "dynamicRegistration": false,
                        "contextSupport": true,
                        "signatureInformation": {
                            "documentationFormat": ["markdown", "plaintext"],
                            "parameterInformation": {
                                "labelOffsetSupport": true
                            },
                            "activeParameterSupport": true
                        }
                    }
                }
    })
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
        diagnostics: Mutex::new(DiagnosticsStore::default()),
        diagnostics_version: AtomicU64::new(0),
        open_versions: Mutex::new(HashMap::new()),
        apply_slot: Mutex::new(ApplySlot::default()),
        apply_lock: Mutex::new(()),
    });
    let reader_server = Arc::clone(&server);
    std::thread::spawn(move || super::reader::read_loop(&reader_server, stdout));
    let root_uri = path_to_uri(root);
    server.request(
        "initialize",
        &json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }],
            "capabilities": client_capabilities()
        }),
    )?;
    server.notify("initialized", &json!({}))?;
    server.notify(
        "workspace/didChangeConfiguration",
        &json!({ "settings": {} }),
    )?;
    Ok(server)
}
