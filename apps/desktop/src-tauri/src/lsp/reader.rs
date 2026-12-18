use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::server::Server;
use super::{CONFIGURATION_ITEM_LIMIT, DIAGNOSTICS_URI_LIMIT};

/// Hands a server-initiated apply-edit to the waiting
/// command thread and reports whether it landed, with the
/// reason when it did not. With no command waiting, the
/// edit is refused immediately and never stored: blocking
/// the reader on an unsolicited edit would stall every
/// later message (diagnostics, responses) behind it, and
/// storing it would let a later, unrelated command apply
/// an edit nobody asked for.
fn answer_apply_edit(server: &Arc<Server>, message: &Value) -> Value {
    let refused = |reason: &str| json!({ "applied": false, "failureReason": reason });
    let Some(edit) = message
        .get("params")
        .and_then(|params| params.get("edit"))
        .cloned()
    else {
        return refused("applyEdit carried no edit");
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    {
        let Ok(mut slot) = server.apply_slot.lock() else {
            return refused("language server apply state unavailable");
        };
        if !slot.waiting {
            return refused("no command is waiting for an edit");
        }
        if slot.pending.is_some() {
            return refused("another edit is already being applied");
        }
        slot.pending = Some((edit, sender));
    }
    /* The waiter answers after applying, or refuses the
     * pending edit when it unregisters, so this wait ends
     * with the command. The timeout is only a backstop
     * against a wedged apply; it must stay well past the
     * request timeout so a slow-but-landing edit is not
     * reported as refused. */
    let outcome = receiver
        .recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| Err("edit was not applied in time".to_owned()));
    if let Ok(mut slot) = server.apply_slot.lock() {
        slot.pending = None;
    }
    match outcome {
        Ok(()) => json!({ "applied": true }),
        Err(reason) => refused(&super::normalize::cap_display(&reason, 500)),
    }
}

/// Answers `workspace/configuration` with one null per
/// requested item, capped: the items array inside a framed
/// message can hold millions of entries, and answering each
/// one allocates. Real servers ask for a handful of
/// sections; past the cap the answer is truncated rather
/// than allocated at message size.
pub(super) fn configuration_result(message: &Value) -> Value {
    let count = message
        .get("params")
        .and_then(|params| params.get("items"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
        .min(CONFIGURATION_ITEM_LIMIT);
    Value::Array(vec![Value::Null; count])
}

/// Stores one diagnostics publish, bounded per file and
/// across files: at most 500 diagnostics for one URI, at
/// most `DIAGNOSTICS_URI_LIMIT` distinct URIs, and no URI
/// longer than a path can be. Updates to a stored URI
/// always land; a publish for a new URI past the cap is
/// dropped. An empty publish clears the URI instead of
/// storing an empty entry, which also frees its slot.
pub(super) fn store_diagnostics(
    diagnostics: &mut std::collections::HashMap<String, Vec<Value>>,
    uri: &str,
    items: &[Value],
) {
    const MAX_DIAGNOSTIC_URI_BYTES: usize = 8192;
    if items.is_empty() {
        diagnostics.remove(uri);
        return;
    }
    if uri.len() > MAX_DIAGNOSTIC_URI_BYTES {
        return;
    }
    if !diagnostics.contains_key(uri) && diagnostics.len() >= DIAGNOSTICS_URI_LIMIT {
        return;
    }
    diagnostics.insert(uri.to_owned(), items.iter().take(500).cloned().collect());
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
                    "workspace/configuration" => configuration_result(&message),
                    "workspace/applyEdit" => answer_apply_edit(server, &message),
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
                            Err(super::normalize::cap_display(
                                error
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("language server error"),
                                500,
                            ))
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
                        /* A versioned publish describes one
                         * synced text; if the document has
                         * since synced newer (or closed), the
                         * ranges are stale and must not replace
                         * fresher diagnostics. */
                        let stale =
                            params
                                .get("version")
                                .and_then(Value::as_i64)
                                .is_some_and(|version| {
                                    server.open_versions.lock().ok().and_then(|versions| {
                                        versions.get(uri).map(|(current, _, _)| *current)
                                    }) != Some(version)
                                });
                        if stale {
                            continue;
                        }
                        if let Ok(mut diagnostics) = server.diagnostics.lock() {
                            store_diagnostics(&mut diagnostics, uri, items);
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
