use super::kind::{language_of, ServerKind};
use super::normalize::StoredDiagnostic;
use super::normalize::*;
use super::reader::{
    configuration_result, read_message, store_diagnostics, DiagnosticsStore, ReadOutcome,
};
use serde_json::{json, Value};
use std::io::BufReader;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

/// A file URI under a fixed absolute root, spelled the way
/// a server on this platform spells it: `file:///tmp/...`
/// has no drive letter, so it is not a file path on
/// Windows and normalization rightly refuses it there.
pub(super) fn file_uri(name: &str) -> String {
    if cfg!(windows) {
        format!("file:///C:/tmp/{name}")
    } else {
        format!("file:///tmp/{name}")
    }
}

/// The filesystem path `file_uri(name)` names.
pub(super) fn abs_path(name: &str) -> std::path::PathBuf {
    if cfg!(windows) {
        std::path::PathBuf::from(r"C:\tmp").join(name)
    } else {
        std::path::PathBuf::from("/tmp").join(name)
    }
}

#[test]
fn uri_round_trip_with_spaces_and_unicode() {
    #[cfg(not(windows))]
    let path = Path::new("/home/user/my project/tiếng việt.py");
    #[cfg(windows)]
    let path = Path::new(r"C:\Users\user\my project\tiếng việt.py");
    let uri = path_to_uri(path);
    assert!(uri.contains("my%20project/"), "{uri}");
    assert_eq!(uri_to_path(&uri).unwrap(), path);
    /* Drive letters parse as drives only on Windows. */
    #[cfg(windows)]
    assert_eq!(
        uri_to_path("file:///C:/code/main.ts").unwrap(),
        PathBuf::from(r"C:\code\main.ts")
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
    let ReadOutcome::Message(message) = read_message(&mut reader) else {
        panic!("expected a message");
    };
    assert_eq!(message["id"], 1);
    assert!(matches!(read_message(&mut reader), ReadOutcome::Fatal(reason) if reason == "exited"));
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
    let normalized = StoredDiagnostic::from_value(&diagnostic)
        .unwrap()
        .to_diagnostic(&|_| "a\u{1F600}b".to_owned());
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
        "targetUri": file_uri("main.py"),
        "targetSelectionRange": {
            "start": { "line": 4, "character": 6 },
            "end": { "line": 4, "character": 7 }
        }
    }]);
    let locations = normalize_locations(&location, None);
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

#[test]
fn framed_message_bounds_reject_hostile_headers() {
    /* An absurd Content-Length must not allocate. */
    let input = b"Content-Length: 18446744073709551615\r\n\r\n{}";
    assert!(matches!(
        read_message(&mut BufReader::new(&input[..])),
        ReadOutcome::Fatal(_)
    ));
    /* Endless headers must not spin the reader forever. */
    let input = "X-Pad: y\r\n".repeat(10_000);
    assert!(matches!(
        read_message(&mut BufReader::new(input.as_bytes())),
        ReadOutcome::Fatal(_)
    ));
    /* An overlong header line is malformed, not buffered. */
    let input = format!("X-Pad: {}\r\n\r\n", "y".repeat(64 * 1024));
    assert!(matches!(
        read_message(&mut BufReader::new(input.as_bytes())),
        ReadOutcome::Fatal(_)
    ));
}

#[test]
fn locations_are_capped() {
    let item = json!({
        "uri": file_uri("main.py"),
        "range": { "start": { "line": 0, "character": 1 }, "end": { "line": 0, "character": 2 } }
    });
    let result = Value::Array(vec![item; 10_000]);
    assert_eq!(normalize_locations(&result, None).len(), 100);
}

#[test]
fn completion_insert_text_is_capped() {
    /* Insert text is edit text: past the cap the item is
     * dropped whole, at the cap it is kept whole. */
    let huge = "x".repeat(64 * 1024 + 1);
    let at_cap = "y".repeat(64 * 1024);
    let result = json!({ "items": [
        { "label": "huge", "insertText": huge },
        { "label": "huge-edit", "textEdit": {
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 1 }
            },
            "newText": huge
        }},
        { "label": "at-cap", "insertText": at_cap },
        { "label": "normal", "insertText": "normal" }
    ]});
    let items = normalize_completion(&result, "x");
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(labels, ["at-cap", "normal"]);
    assert_eq!(items[0].insert_text.len(), 64 * 1024);
}

#[test]
fn configuration_result_is_capped() {
    let many = json!({ "params": { "items": vec![Value::Null; 100_000] } });
    assert_eq!(configuration_result(&many).as_array().unwrap().len(), 1024);
    let few = json!({ "params": { "items": [{}, {}, {}] } });
    assert_eq!(configuration_result(&few).as_array().unwrap().len(), 3);
    assert_eq!(
        configuration_result(&json!({})).as_array().unwrap().len(),
        0
    );
}

#[test]
fn diagnostics_map_caps_distinct_uris() {
    let mut diagnostics = DiagnosticsStore::default();
    let one = vec![json!({
        "range": { "start": { "line": 0, "character": 0 },
                   "end": { "line": 0, "character": 1 } },
        "message": "x"
    })];
    for index in 0..1024 {
        store_diagnostics(&mut diagnostics, &format!("file:///tmp/f{index}.py"), &one);
    }
    assert_eq!(diagnostics.len(), 1024);
    /* A new URI past the cap is dropped... */
    store_diagnostics(&mut diagnostics, "file:///tmp/new.py", &one);
    assert!(!diagnostics.contains("file:///tmp/new.py"));
    /* ...but an update to a stored URI always lands, and
     * the per-file cap still applies. */
    let many = vec![one[0].clone(); 600];
    store_diagnostics(&mut diagnostics, "file:///tmp/f0.py", &many);
    assert_eq!(diagnostics.get("file:///tmp/f0.py").unwrap().len(), 500);
    /* An empty publish clears the URI and frees its slot. */
    store_diagnostics(&mut diagnostics, "file:///tmp/f0.py", &[]);
    assert!(!diagnostics.contains("file:///tmp/f0.py"));
    store_diagnostics(&mut diagnostics, "file:///tmp/new.py", &one);
    assert!(diagnostics.contains("file:///tmp/new.py"));
    /* An overlong URI is never stored as a key. */
    let overlong = format!("file:///tmp/{}.py", "x".repeat(8192));
    store_diagnostics(&mut diagnostics, &overlong, &one);
    assert!(!diagnostics.contains(&overlong));
}

#[cfg(unix)]
#[test]
fn location_targets_must_be_regular_files() {
    /* A device or directory at a target URI is not opened:
     * the location keeps its raw column and no preview.
     * /dev/zero in particular must not be read. */
    for uri in ["file:///dev/zero", "file:///tmp"] {
        let result = json!([{
            "uri": uri,
            "range": {
                "start": { "line": 0, "character": 5 },
                "end": { "line": 0, "character": 6 }
            }
        }]);
        let locations = normalize_locations(&result, None);
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].column, 5);
        assert!(locations[0].preview.is_none());
    }
}

#[test]
fn location_cache_reads_only_needed_lines() {
    let temp_guard_19 = tempfile::tempdir().unwrap();
    let root = temp_guard_19.path().to_path_buf();
    let path = root.join("target.py");
    let big = "a".repeat(1_000_000);
    std::fs::write(&path, format!("{big}\nx\u{1F600}y\n{big}\n")).unwrap();
    let needed = std::collections::BTreeSet::from([1]);
    let mut cache = std::collections::HashMap::new();
    let mut cached_bytes = 0;
    let mut scan_budget = 32 * 1024 * 1024;
    cache_needed_lines(
        &path,
        &needed,
        &mut cache,
        &mut cached_bytes,
        &mut scan_budget,
    );
    /* Only the referenced line is retained, and the scan
     * stops after it instead of reading the whole file. */
    assert_eq!(cache.len(), 1);
    assert_eq!(cache[&1], "x\u{1F600}y");
    assert_eq!(cached_bytes, "x\u{1F600}y".len());
    assert_eq!(
        scan_budget,
        32 * 1024 * 1024 - (1_000_001 + "x\u{1F600}y\n".len())
    );
    /* A scan budget that runs out before the needed line
     * leaves it uncached rather than caching a prefix. */
    let mut cache = std::collections::HashMap::new();
    let mut cached_bytes = 0;
    let mut scan_budget = 10;
    cache_needed_lines(
        &path,
        &needed,
        &mut cache,
        &mut cached_bytes,
        &mut scan_budget,
    );
    assert!(cache.is_empty());
    assert_eq!(cached_bytes, 0);
    /* A line that does not fit the remaining total cache
     * budget is not retained. */
    let mut cache = std::collections::HashMap::new();
    let mut cached_bytes = super::LOCATION_CACHE_BYTES_LIMIT - 2;
    let mut scan_budget = 32 * 1024 * 1024;
    cache_needed_lines(
        &path,
        &needed,
        &mut cache,
        &mut cached_bytes,
        &mut scan_budget,
    );
    assert!(cache.is_empty());
}

#[test]
fn location_cache_caps_total_bytes_across_files() {
    /* Three targets whose referenced lines are each 2.4 MB:
     * the first fits the 4 MiB total cache budget and
     * converts its column, the rest keep raw columns
     * instead of multiplying the cache per file. */
    let temp_guard_20 = tempfile::tempdir().unwrap();
    let root = temp_guard_20.path().to_path_buf();
    let line = "\u{1F600}".repeat(600_000);
    let mut items = Vec::new();
    for index in 0..3 {
        let path = root.join(format!("f{index}.py"));
        std::fs::write(&path, format!("{line}\n")).unwrap();
        items.push(json!({
            "uri": path_to_uri(&path),
            "range": {
                "start": { "line": 0, "character": 1_200_000 },
                "end": { "line": 0, "character": 1_200_000 }
            }
        }));
    }
    let locations = normalize_locations(&Value::Array(items), None);
    let columns: Vec<usize> = locations.iter().map(|location| location.column).collect();
    assert_eq!(columns, [600_000, 1_200_000, 1_200_000]);
}

#[test]
fn node_flooded_message_is_skipped_not_parsed() {
    /* 200,000 tiny values in well under the byte cap: the
     * node budget refuses the parse, and framing stays in
     * sync for the message after it. */
    let flood = format!("[{}]", "0,".repeat(200_000));
    let good = "{\"id\": 7}";
    let input = format!(
        "Content-Length: {}\r\n\r\n{}Content-Length: {}\r\n\r\n{}",
        flood.len(),
        flood,
        good.len(),
        good
    );
    let mut reader = BufReader::new(input.as_bytes());
    assert!(matches!(read_message(&mut reader), ReadOutcome::Skipped));
    let ReadOutcome::Message(message) = read_message(&mut reader) else {
        panic!("expected the message after the flood");
    };
    assert_eq!(message["id"], 7);
}

#[test]
fn diagnostics_store_is_byte_capped() {
    let mut diagnostics = DiagnosticsStore::default();
    let huge = vec![
        json!({
            "range": { "start": { "line": 0, "character": 0 },
                       "end": { "line": 0, "character": 1 } },
            "message": "x".repeat(100_000)
        });
        500
    ];
    store_diagnostics(&mut diagnostics, "file:///tmp/big.py", &huge);
    let stored = diagnostics.get("file:///tmp/big.py").unwrap();
    /* Messages cap at display length and the per-URI byte
     * budget stops the publish far below 500 entries. */
    assert!(stored.len() < 500, "stored {}", stored.len());
    assert!(!stored.is_empty());
}

#[test]
fn malformed_body_is_skipped_and_framing_stays_in_sync() {
    /* One framed but unparsable message (bad JSON, invalid
     * UTF-8, empty body) must not wedge the session: its
     * length was honored, so the next message parses. */
    let good = br#"{"jsonrpc":"2.0","id":7,"result":null}"#;
    for bad in [&b"not json"[..], b"\xff\xfe{}", b"", b"{\"id\":"] {
        let mut input = format!("Content-Length: {}\r\n\r\n", bad.len()).into_bytes();
        input.extend_from_slice(bad);
        input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", good.len()).as_bytes());
        input.extend_from_slice(good);
        let mut reader = BufReader::new(&input[..]);
        assert!(
            matches!(read_message(&mut reader), ReadOutcome::Skipped),
            "body {bad:?}"
        );
        let ReadOutcome::Message(message) = read_message(&mut reader) else {
            panic!("expected the message after {bad:?}");
        };
        assert_eq!(message["id"], 7);
    }
}

#[test]
fn broken_framing_is_fatal_with_a_reason() {
    /* Framing that cannot resynchronize ends the session
     * with a stated reason, never a silent reader death
     * behind a live process. */
    let cases: &[&[u8]] = &[
        b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}",
        b"Content-Length: soon\r\n\r\n{}",
        b"Content-Length: -1\r\n\r\n{}",
        b"Content-Length: 2\r\nContent-Length: 3\r\n\r\n{}",
        b"garbage without a colon\r\n\r\n",
        b"Content-Length: 10\r\n\r\n{}",
        b"Content-Length: 2\r\n",
        b"Content-Length: 1073741824\r\n\r\n{}",
    ];
    for input in cases {
        let ReadOutcome::Fatal(reason) = read_message(&mut BufReader::new(&input[..])) else {
            panic!("expected fatal for {:?}", String::from_utf8_lossy(input));
        };
        assert!(
            reason.contains("malformed") && reason.contains("session terminated"),
            "{reason}"
        );
    }
    /* A clean EOF between messages is an exit, not a
     * malformation. */
    assert!(matches!(
        read_message(&mut BufReader::new(&b""[..])),
        ReadOutcome::Fatal(reason) if reason == "exited"
    ));
}
