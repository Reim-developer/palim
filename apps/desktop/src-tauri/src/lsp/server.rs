use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{json, Value};

use super::discovery::find_binary;
use super::kind::ServerKind;
use super::normalize::path_to_uri;
use super::reader::DiagnosticsStore;
use super::REQUEST_TIMEOUT;

/// Frames queued for the writer thread. Bounded so a
/// server that stops reading its stdin cannot accumulate
/// unbounded document syncs in memory; a full queue for
/// [`SEND_TIMEOUT`] ends the session instead (see
/// [`Server::send`]).
const SEND_QUEUE_LIMIT: usize = 64;
/// How long [`Server::send`] waits for queue space before
/// declaring the session wedged and terminating it. The
/// write itself happens on the writer thread, so no caller
/// ever blocks on the pipe, and this bound is on queueing,
/// not on the server answering.
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Server-initiated apply-edits queued for the waiting
/// command. Sequential edits during one command queue in
/// order instead of blocking the reader; past this many,
/// further edits are refused immediately.
pub(super) const APPLY_QUEUE_LIMIT: usize = 16;

pub(super) struct Server {
    pub(super) kind: ServerKind,
    pub(super) child: Mutex<Child>,
    /// Queue to the writer thread that owns the child's
    /// stdin. Taken by [`Server::terminate`] so the writer
    /// exits and later sends fail fast with the reason.
    pub(super) stdin_tx: Mutex<Option<SyncSender<Vec<u8>>>>,
    /// Why the session ended, once it has: malformed
    /// framing, a write failure, a wedged input queue, or
    /// the server exiting. Set exactly once, by
    /// [`Server::terminate`], which also kills the child,
    /// so a dead session is never reported ready or reused
    /// while its process lingers.
    pub(super) dead: Mutex<Option<String>>,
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
    /// nobody. Accepted edits queue for the waiter, which
    /// applies each and sends its answer; the reader thread
    /// never waits on an apply, so diagnostics and responses
    /// behind an edit keep flowing.
    pub(super) apply_slot: Mutex<ApplySlot>,
    /// Serializes requests that accept apply-edits, so at
    /// most one waiter exists per server and every accepted
    /// edit is attributed to the command that asked for it.
    pub(super) apply_lock: Mutex<()>,
}

#[derive(Default)]
pub(super) struct ApplySlot {
    pub(super) waiting: bool,
    pub(super) queue: VecDeque<PendingApply>,
}

/// One accepted apply-edit awaiting the command thread.
/// The answer is sent by whoever resolves it (the waiter
/// after applying, or the waiter's drop refusing it), never
/// by the reader thread that received it.
pub(super) struct PendingApply {
    pub(super) id: i64,
    pub(super) edit: Value,
}

impl Server {
    /// Why the session ended, when it has.
    pub(super) fn dead_reason(&self) -> Option<String> {
        self.dead.lock().ok().and_then(|dead| dead.clone())
    }

    /// Ends the session visibly and for good: records the
    /// reason (the first one wins), fails every pending
    /// request with it, drops queued apply-edits unanswered
    /// (the process is going away), closes the input queue,
    /// and kills and reaps the child. Idempotent, and safe
    /// from any thread, including the reader and writer.
    /// After this, [`Server::is_alive`] is false, so the
    /// manager reports the reason and respawns on the next
    /// request instead of reusing a wedged process whose
    /// requests would time out forever.
    pub(super) fn terminate(&self, reason: &str) {
        {
            let Ok(mut dead) = self.dead.lock() else {
                return;
            };
            if dead.is_some() {
                return;
            }
            *dead = Some(reason.to_owned());
        }
        if let Ok(mut stdin_tx) = self.stdin_tx.lock() {
            *stdin_tx = None;
        }
        if let Ok(mut slot) = self.apply_slot.lock() {
            slot.waiting = false;
            slot.queue.clear();
        }
        if let Ok(mut pending) = self.pending.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(reason.to_owned()));
            }
        }
        /* Kill, then reap by polling: holding the child
         * lock across a blocking wait would stall status
         * checks behind a process slow to die. A child that
         * somehow outlives the poll is reaped by the next
         * `is_alive` check; the session is already marked
         * dead either way. */
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let exited = self
                .child
                .lock()
                .is_ok_and(|mut child| !matches!(child.try_wait(), Ok(None)));
            if exited || std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Queues one framed message for the writer thread.
    /// Never blocks on the pipe itself: the only wait is
    /// for bounded-queue space, capped at [`SEND_TIMEOUT`],
    /// after which the session is terminated and the error
    /// says so. A frame is queued whole or not at all, so a
    /// timed-out send cannot corrupt framing. Write errors
    /// surface asynchronously: the writer terminates the
    /// session, and the next send (or pending request)
    /// fails with that reason instead of hanging.
    pub(super) fn send(&self, message: &Value) -> Result<(), String> {
        if let Some(reason) = self.dead_reason() {
            return Err(reason);
        }
        let body = serde_json::to_vec(message).map_err(|error| error.to_string())?;
        let mut frame = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        frame.extend_from_slice(&body);
        let sender = self
            .stdin_tx
            .lock()
            .map_err(|_| "language server stdin lock poisoned".to_owned())?
            .clone()
            .ok_or_else(|| {
                self.dead_reason()
                    .unwrap_or_else(|| format!("{} stdin is closed", self.kind.label()))
            })?;
        let deadline = std::time::Instant::now() + SEND_TIMEOUT;
        loop {
            match sender.try_send(frame) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Disconnected(_)) => {
                    return Err(self
                        .dead_reason()
                        .unwrap_or_else(|| format!("{} stdin is closed", self.kind.label())));
                }
                Err(TrySendError::Full(returned)) => {
                    frame = returned;
                    if let Some(reason) = self.dead_reason() {
                        return Err(reason);
                    }
                    if std::time::Instant::now() >= deadline {
                        let reason = format!(
                            "{} stopped reading input; session terminated",
                            self.kind.label()
                        );
                        self.terminate(&reason);
                        return Err(reason);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    /// Answers one server-initiated apply-edit with whether
    /// it landed, and the reason when it did not.
    pub(super) fn send_apply_answer(&self, id: i64, outcome: &Result<(), String>) {
        let result = match outcome {
            Ok(()) => json!({ "applied": true }),
            Err(reason) => json!({
                "applied": false,
                "failureReason": super::normalize::cap_display(reason, 500),
            }),
        };
        let _ = self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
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
                    /* Drain edits that arrived just before
                     * the response: the reader queued them
                     * ahead of it in stream order, they were
                     * solicited by this command, and leaving
                     * them queued would answer them with a
                     * refusal for no reason other than message
                     * ordering. Only on success: a failed or
                     * terminated command does not get its
                     * queued edits applied after the fact, and
                     * the waiter's drop refuses them. */
                    if result.is_ok() {
                        self.drain_queued_apply(apply, &mut apply_error);
                    }
                    if let Some(error) = apply_error {
                        return Err(error);
                    }
                    return result;
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(self
                        .dead_reason()
                        .unwrap_or_else(|| format!("{} exited", self.kind.label())));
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

    /// Applies the oldest queued edit, if any, and answers
    /// it. One per call, so a queue of edits cannot starve
    /// the response and deadline checks between polls.
    fn drain_pending_apply(
        &self,
        apply: &mut dyn FnMut(&Value) -> Result<(), String>,
        apply_error: &mut Option<String>,
    ) {
        let waiting = self
            .apply_slot
            .lock()
            .ok()
            .and_then(|mut slot| slot.queue.pop_front());
        if let Some(pending) = waiting {
            let outcome = apply(&pending.edit);
            if let Err(error) = &outcome {
                apply_error.get_or_insert_with(|| error.clone());
            }
            self.send_apply_answer(pending.id, &outcome);
        }
    }

    /// Applies every edit queued at entry, in order. The
    /// count is snapshotted so an edit arriving during the
    /// drain is left for the waiter's drop to refuse rather
    /// than extending this command past its response.
    fn drain_queued_apply(
        &self,
        apply: &mut dyn FnMut(&Value) -> Result<(), String>,
        apply_error: &mut Option<String>,
    ) {
        let queued = self.apply_slot.lock().map_or(0, |slot| slot.queue.len());
        for _ in 0..queued {
            self.drain_pending_apply(apply, apply_error);
        }
    }

    pub(super) fn is_alive(&self) -> bool {
        self.dead_reason().is_none()
            && self
                .child
                .lock()
                .is_ok_and(|mut child| matches!(child.try_wait(), Ok(None)))
    }
}

/// Registration of the one thread currently accepting
/// server apply-edits. Dropping it unregisters and refuses
/// any edits still queued, so no edit is left unanswered
/// by a command that already finished, and a stale edit
/// can never be picked up by the next command.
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
        let queued: Vec<PendingApply> = self
            .server
            .apply_slot
            .lock()
            .map(|mut slot| {
                slot.waiting = false;
                slot.queue.drain(..).collect()
            })
            .unwrap_or_default();
        for pending in queued {
            self.server.send_apply_answer(
                pending.id,
                &Err("the command that requested this edit already finished".to_owned()),
            );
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

/// Owns the child's stdin and writes queued frames in
/// order. This is the one thread that may block on the
/// pipe; when a write fails the session is terminated with
/// the reason, which unblocks every waiter and lets the
/// manager respawn, instead of each caller discovering the
/// broken pipe (or hanging on a full one) separately.
fn write_loop(
    server: &Weak<Server>,
    mut stdin: std::process::ChildStdin,
    queue: &std::sync::mpsc::Receiver<Vec<u8>>,
) {
    while let Ok(frame) = queue.recv() {
        if let Err(error) = stdin.write_all(&frame).and_then(|()| stdin.flush()) {
            if let Some(server) = server.upgrade() {
                server.terminate(&format!(
                    "{} write failed: {error}; session terminated",
                    server.kind.label()
                ));
            }
            return;
        }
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
    /* Dropping a `Child` does not kill it: every failure
     * path from here terminates the process explicitly, or
     * a server that fails initialize would linger orphaned
     * with the reader thread holding it alive. */
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("{} has no stdio pipes", kind.label()));
    };
    let (stdin_tx, stdin_rx) = std::sync::mpsc::sync_channel(SEND_QUEUE_LIMIT);
    let server = Arc::new(Server {
        kind,
        child: Mutex::new(child),
        stdin_tx: Mutex::new(Some(stdin_tx)),
        dead: Mutex::new(None),
        next_id: AtomicI64::new(0),
        pending: Mutex::new(HashMap::new()),
        diagnostics: Mutex::new(DiagnosticsStore::default()),
        diagnostics_version: AtomicU64::new(0),
        open_versions: Mutex::new(HashMap::new()),
        apply_slot: Mutex::new(ApplySlot::default()),
        apply_lock: Mutex::new(()),
    });
    let writer_server = Arc::downgrade(&server);
    std::thread::spawn(move || write_loop(&writer_server, stdin, &stdin_rx));
    let reader_server = Arc::clone(&server);
    std::thread::spawn(move || super::reader::read_loop(&reader_server, stdout));
    let root_uri = path_to_uri(root);
    let started = server
        .request(
            "initialize",
            &json!({
                "processId": std::process::id(),
                "rootUri": root_uri,
                "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }],
                "capabilities": client_capabilities()
            }),
        )
        .and_then(|_| server.notify("initialized", &json!({})))
        .and_then(|()| {
            server.notify(
                "workspace/didChangeConfiguration",
                &json!({ "settings": {} }),
            )
        });
    match started {
        Ok(()) => Ok(server),
        Err(error) => {
            server.terminate(&error);
            Err(error)
        }
    }
}
