use super::kind::{language_of, ServerKind};
use super::manager::LspManager;
use super::normalize::*;
use super::server::read_message;
use super::types::Snapshot;
use serde_json::{json, Value};
use std::io::BufReader;
use std::path::Path;
#[cfg(windows)]
use std::path::PathBuf;
use std::time::Duration;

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
#[allow(clippy::too_many_lines)] // One end-to-end scenario per server.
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
        .definition(
            &snapshot,
            3,
            25,
            "const message: number = greet(\"palim\");",
        )
        .unwrap();
    assert_eq!(definition.len(), 1);
    assert_eq!(definition[0].line, 0);
    let hover = manager
        .hover(
            &snapshot,
            3,
            25,
            "const message: number = greet(\"palim\");",
        )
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
    assert_eq!(normalize_locations(&result).len(), 100);
}
