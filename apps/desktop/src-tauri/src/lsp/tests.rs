use super::kind::{language_of, ServerKind};
use super::normalize::*;
use super::reader::{configuration_result, read_message, store_diagnostics};
use serde_json::{json, Value};
use std::io::BufReader;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;

#[test]
fn uri_round_trip_with_spaces_and_unicode() {
    let path = Path::new("/home/user/my project/tiếng việt.py");
    let uri = path_to_uri(path);
    assert!(uri.starts_with("file:///home/user/my%20project/"));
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
    assert!(read_message(&mut BufReader::new(&input[..])).is_none());
    /* Endless headers must not spin the reader forever. */
    let input = "X-Pad: y\r\n".repeat(10_000);
    assert!(read_message(&mut BufReader::new(input.as_bytes())).is_none());
    /* An overlong header line is malformed, not buffered. */
    let input = format!("X-Pad: {}\r\n\r\n", "y".repeat(64 * 1024));
    assert!(read_message(&mut BufReader::new(input.as_bytes())).is_none());
}

#[test]
fn locations_are_capped() {
    let item = json!({
        "uri": "file:///tmp/main.py",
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
    let mut diagnostics = std::collections::HashMap::new();
    let one = vec![json!({ "message": "x" })];
    for index in 0..1024 {
        store_diagnostics(&mut diagnostics, &format!("file:///tmp/f{index}.py"), &one);
    }
    assert_eq!(diagnostics.len(), 1024);
    /* A new URI past the cap is dropped... */
    store_diagnostics(&mut diagnostics, "file:///tmp/new.py", &one);
    assert!(!diagnostics.contains_key("file:///tmp/new.py"));
    /* ...but an update to a stored URI always lands, and
     * the per-file cap still applies. */
    let many = vec![json!({ "message": "x" }); 600];
    store_diagnostics(&mut diagnostics, "file:///tmp/f0.py", &many);
    assert_eq!(diagnostics["file:///tmp/f0.py"].len(), 500);
    /* An empty publish clears the URI and frees its slot. */
    store_diagnostics(&mut diagnostics, "file:///tmp/f0.py", &[]);
    assert!(!diagnostics.contains_key("file:///tmp/f0.py"));
    store_diagnostics(&mut diagnostics, "file:///tmp/new.py", &one);
    assert!(diagnostics.contains_key("file:///tmp/new.py"));
    /* An overlong URI is never stored as a key. */
    let overlong = format!("file:///tmp/{}.py", "x".repeat(8192));
    store_diagnostics(&mut diagnostics, &overlong, &one);
    assert!(!diagnostics.contains_key(&overlong));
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
    let root = std::env::temp_dir().join(format!("palim-lsp-lines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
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
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn location_cache_caps_total_bytes_across_files() {
    /* Three targets whose referenced lines are each 2.4 MB:
     * the first fits the 4 MiB total cache budget and
     * converts its column, the rest keep raw columns
     * instead of multiplying the cache per file. */
    let root = std::env::temp_dir().join(format!("palim-lsp-total-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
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
    let _ = std::fs::remove_dir_all(&root);
}
