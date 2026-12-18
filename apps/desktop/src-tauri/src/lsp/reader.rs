use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use super::normalize::StoredDiagnostic;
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

/// Stored diagnostics for one server, bounded by count and
/// by bytes per file and in aggregate. A count cap alone
/// does not bound memory: 500 diagnostics with 2,000-char
/// messages across 1,024 URIs is a gigabyte of strings.
/// Extraction caps each message at publish time; this store
/// accounts the bytes and drops the tail of a publish that
/// would pass a cap, so one hostile file cannot evict or
/// outgrow the rest.
#[derive(Default)]
pub(super) struct DiagnosticsStore {
    by_uri: std::collections::HashMap<String, Vec<StoredDiagnostic>>,
    bytes: usize,
}

/// Most diagnostics stored for one URI.
const DIAGNOSTICS_PER_URI_LIMIT: usize = 500;
/// Most stored diagnostic bytes for one URI.
const DIAGNOSTICS_PER_URI_BYTES: usize = 128 * 1024;
/// Most stored diagnostic bytes across all URIs.
const DIAGNOSTICS_TOTAL_BYTES: usize = 4 * 1024 * 1024;
/// Longest URI stored as a key.
const MAX_DIAGNOSTIC_URI_BYTES: usize = 8192;

impl DiagnosticsStore {
    pub(super) fn get(&self, uri: &str) -> Option<&[StoredDiagnostic]> {
        self.by_uri.get(uri).map(Vec::as_slice)
    }

    pub(super) fn remove(&mut self, uri: &str) {
        if let Some(removed) = self.by_uri.remove(uri) {
            self.bytes -= removed
                .iter()
                .map(StoredDiagnostic::stored_bytes)
                .sum::<usize>();
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.by_uri.len()
    }

    #[cfg(test)]
    pub(super) fn contains(&self, uri: &str) -> bool {
        self.by_uri.contains_key(uri)
    }
}

/// Stores one diagnostics publish. Updates to a stored URI
/// always land (within the byte caps); a publish for a new
/// URI past the URI cap is dropped. An empty publish clears
/// the URI instead of storing an empty entry, which also
/// frees its slot and its bytes.
pub(super) fn store_diagnostics(store: &mut DiagnosticsStore, uri: &str, items: &[Value]) {
    if items.is_empty() {
        store.remove(uri);
        return;
    }
    if uri.len() > MAX_DIAGNOSTIC_URI_BYTES {
        return;
    }
    if !store.by_uri.contains_key(uri) && store.by_uri.len() >= DIAGNOSTICS_URI_LIMIT {
        return;
    }
    /* The replaced entry's bytes free up before the caps
     * are judged, so an update is never refused for the
     * size of what it replaces. */
    let replaced_bytes = store.by_uri.get(uri).map_or(0, |old| {
        old.iter().map(StoredDiagnostic::stored_bytes).sum()
    });
    let aggregate_budget = DIAGNOSTICS_TOTAL_BYTES
        .saturating_sub(store.bytes - replaced_bytes)
        .min(DIAGNOSTICS_PER_URI_BYTES);
    let mut stored = Vec::new();
    let mut stored_bytes = 0_usize;
    for item in items.iter().take(DIAGNOSTICS_PER_URI_LIMIT) {
        let Some(diagnostic) = StoredDiagnostic::from_value(item) else {
            continue;
        };
        let bytes = diagnostic.stored_bytes();
        if stored_bytes + bytes > aggregate_budget {
            break;
        }
        stored_bytes += bytes;
        stored.push(diagnostic);
    }
    store.bytes = store.bytes - replaced_bytes + stored_bytes;
    if stored.is_empty() {
        store.by_uri.remove(uri);
    } else {
        store.by_uri.insert(uri.to_owned(), stored);
    }
}

/// Reads framed messages until the server exits, dispatching
/// responses to waiters, storing published diagnostics, and
/// answering server-initiated requests with the minimum the
/// protocol requires.
pub(super) fn read_loop(server: &Arc<Server>, stdout: std::process::ChildStdout) {
    let mut reader = BufReader::new(stdout);
    loop {
        let message = match read_message(&mut reader) {
            ReadOutcome::Message(message) => message,
            /* An oversized or node-flooded message is
             * skipped, not fatal: framing stays in sync
             * because its body was read and discarded. */
            ReadOutcome::Skipped => continue,
            ReadOutcome::Eof => break,
        };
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

/// Outcome of reading one framed message.
pub(super) enum ReadOutcome {
    /// A parsed message within every bound.
    Message(Value),
    /// A framed message past a bound; its body was read and
    /// discarded, so the stream stays in sync.
    Skipped,
    /// EOF or a malformed header; the stream cannot
    /// resynchronize after either.
    Eof,
}

/// Largest framed message accepted. A language server is a
/// subprocess, not a trusted peer: an unbounded
/// `Content-Length` or header line must not allocate
/// without limit. Eight mebibytes covers a large
/// completion or edit payload whole.
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
/// Most JSON values one message may carry, estimated by
/// counting structural tokens outside strings before
/// parsing. Byte size alone does not bound parsed memory:
/// a 32 MiB body of tiny objects parses into gigabytes of
/// `Value` nodes. The node budget is what bounds the
/// parse; the byte cap bounds the body.
const MAX_MESSAGE_NODES: usize = 100_000;
const MAX_HEADER_LINE_BYTES: u64 = 8 * 1024;
const MAX_HEADERS: usize = 64;

/// Counts structural tokens (`{`, `[`, `,`, `:`, string
/// starts) outside strings. Every JSON value contributes
/// at least one, so this over-counts nodes, never
/// under-counts them.
fn structural_tokens(body: &[u8]) -> usize {
    let mut count = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for &byte in body {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
        } else {
            match byte {
                b'"' => {
                    in_string = true;
                    count += 1;
                }
                b'{' | b'[' | b',' | b':' => count += 1,
                _ => {}
            }
        }
    }
    count
}

pub(super) fn read_message(reader: &mut impl BufRead) -> ReadOutcome {
    let mut length: Option<usize> = None;
    let mut headers = 0_usize;
    loop {
        headers += 1;
        if headers > MAX_HEADERS {
            return ReadOutcome::Eof;
        }
        let mut line = String::new();
        match reader
            .by_ref()
            .take(MAX_HEADER_LINE_BYTES)
            .read_line(&mut line)
        {
            Ok(0) | Err(_) => return ReadOutcome::Eof,
            Ok(_) => {}
        }
        if line.len() as u64 >= MAX_HEADER_LINE_BYTES && !line.ends_with('\n') {
            return ReadOutcome::Eof;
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
    let Some(length) = length else {
        return ReadOutcome::Eof;
    };
    if length > MAX_MESSAGE_BYTES {
        /* Discard the body in bounded chunks so framing
         * stays in sync without allocating it. A body that
         * never arrives ends the stream at EOF. */
        let mut remaining = length as u64;
        let mut sink = [0_u8; 8192];
        while remaining > 0 {
            let want = remaining.min(sink.len() as u64) as usize;
            match reader.read(&mut sink[..want]) {
                Ok(0) | Err(_) => return ReadOutcome::Eof,
                Ok(read) => remaining -= read as u64,
            }
        }
        return ReadOutcome::Skipped;
    }
    let mut body = vec![0_u8; length];
    if reader.read_exact(&mut body).is_err() {
        return ReadOutcome::Eof;
    }
    if structural_tokens(&body) > MAX_MESSAGE_NODES {
        return ReadOutcome::Skipped;
    }
    match serde_json::from_slice(&body) {
        Ok(message) => ReadOutcome::Message(message),
        Err(_) => ReadOutcome::Eof,
    }
}
