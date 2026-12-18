use super::actions::normalize_code_actions;
use super::apply::prepare_edits;
#[cfg_attr(windows, allow(unused_imports))]
use super::edit::{canonical_path_key, normalize_workspace_edit, validate_workspace_edit};
use super::normalize::normalize_locations;
use super::signature::normalize_signature_help;
use super::tests::{abs_path, file_uri};
use super::types::{LspFileEdits, LspTextEdit, LspWorkspaceEdit};
use palim_core::Document;
use serde_json::{json, Value};

fn text_edit(line: u64, start: u64, end: u64, new_text: &str) -> Value {
    json!({
        "range": {
            "start": { "line": line, "character": start },
            "end": { "line": line, "character": end }
        },
        "newText": new_text
    })
}

#[test]
fn workspace_edit_prefers_document_changes() {
    /* Both shapes present: documentChanges wins and
     * changes is ignored, never merged or double-applied. */
    let result = json!({
        "changes": {
            file_uri("a.py"): [text_edit(0, 0, 3, "from-changes")],
            file_uri("only-in-changes.py"): [text_edit(0, 0, 3, "new")]
        },
        "documentChanges": [{
            "textDocument": { "uri": file_uri("a.py"), "version": 2 },
            "edits": [text_edit(1, 0, 3, "new")]
        }, {
            "textDocument": { "uri": file_uri("b.py"), "version": null },
            "edits": [text_edit(0, 4, 7, "new\r\nname")]
        }]
    });
    let edit = normalize_workspace_edit(&result).unwrap();
    assert_eq!(edit.files.len(), 2);
    assert_eq!(edit.files[0].edits.len(), 1);
    assert_eq!(edit.files[0].edits[0].line, 1);
    assert_eq!(edit.files[0].expected_version, Some(2));
    assert_eq!(edit.files[1].expected_version, None);
    /* Line endings normalize to the document's internal LF. */
    assert_eq!(edit.files[1].edits[0].new_text, "new\nname");
    assert!(normalize_workspace_edit(&Value::Null)
        .unwrap()
        .files
        .is_empty());
    /* An empty documentChanges list still wins: the edit is
     * empty, not the changes map behind it. */
    let empty = json!({
        "changes": { file_uri("a.py"): [text_edit(0, 0, 3, "new")] },
        "documentChanges": []
    });
    assert!(normalize_workspace_edit(&empty).unwrap().files.is_empty());
    /* changes alone still works and carries no version. */
    let changes_only = json!({
        "changes": { file_uri("a.py"): [text_edit(0, 0, 3, "new")] }
    });
    let edit = normalize_workspace_edit(&changes_only).unwrap();
    assert_eq!(edit.files.len(), 1);
    assert_eq!(edit.files[0].expected_version, None);
}

#[test]
fn workspace_edit_refuses_duplicate_canonical_paths() {
    /* Same file twice in documentChanges, spelled two ways. */
    let duplicate = json!({ "documentChanges": [{
        "textDocument": { "uri": file_uri("a.py"), "version": 1 },
        "edits": [text_edit(0, 0, 1, "x")]
    }, {
        "textDocument": { "uri": file_uri("./a.py"), "version": 1 },
        "edits": [text_edit(1, 0, 1, "y")]
    }]});
    assert!(normalize_workspace_edit(&duplicate)
        .unwrap_err()
        .contains("twice"));
    /* Same file twice in the changes map via distinct URIs. */
    let duplicate = json!({ "changes": {
        file_uri("a.py"): [text_edit(0, 0, 1, "x")],
        file_uri("sub/../a.py"): [text_edit(1, 0, 1, "y")]
    }});
    assert!(normalize_workspace_edit(&duplicate)
        .unwrap_err()
        .contains("twice"));
    /* A malformed version refuses rather than dropping the
     * stale-edit guard silently. */
    let bad_version = json!({ "documentChanges": [{
        "textDocument": { "uri": file_uri("a.py"), "version": "two" },
        "edits": [text_edit(0, 0, 1, "x")]
    }]});
    assert!(normalize_workspace_edit(&bad_version).is_err());
}

#[test]
fn workspace_edit_refuses_hostile_payloads() {
    /* Resource operations are refused, not half-applied. */
    let resource = json!({ "documentChanges": [{
        "kind": "rename",
        "oldUri": file_uri("a.py"),
        "newUri": file_uri("b.py")
    }]});
    assert!(normalize_workspace_edit(&resource)
        .unwrap_err()
        .contains("does not apply"));
    /* Non-file URIs never become paths. */
    let untitled = json!({ "changes": {
        "untitled:Untitled-1": [text_edit(0, 0, 1, "x")]
    }});
    assert!(normalize_workspace_edit(&untitled).is_err());
    /* Backwards and malformed ranges refuse the whole edit. */
    let backwards = json!({ "changes": {
        file_uri("a.py"): [text_edit(0, 5, 2, "x")]
    }});
    assert!(normalize_workspace_edit(&backwards).is_err());
    assert!(normalize_workspace_edit(&json!({ "changes": [] })).is_err());
    assert!(normalize_workspace_edit(&json!({ "documentChanges": [{}] })).is_err());
    /* Edit count cap: one past the limit refuses. */
    let many: Vec<Value> = (0..1001).map(|line| text_edit(line, 0, 1, "x")).collect();
    let oversized = json!({ "changes": { file_uri("a.py"): many } });
    assert!(normalize_workspace_edit(&oversized)
        .unwrap_err()
        .contains("too large"));
    /* File count cap. */
    let mut changes = serde_json::Map::new();
    for index in 0..101 {
        changes.insert(
            file_uri(&format!("f{index}.py")),
            json!([text_edit(0, 0, 1, "x")]),
        );
    }
    assert!(normalize_workspace_edit(&json!({ "changes": changes })).is_err());
    /* Replacement text cap. */
    let huge = json!({ "changes": {
        file_uri("a.py"): [text_edit(0, 0, 1, &"x".repeat(1024 * 1024 + 1))]
    }});
    assert!(normalize_workspace_edit(&huge).is_err());
}

#[test]
fn ipc_edit_validation_rechecks_caps() {
    let edit = |path: &str| LspFileEdits {
        path: path.to_owned(),
        expected_version: None,
        edits: vec![LspTextEdit {
            line: 0,
            column: 0,
            end_line: 0,
            end_column: 1,
            new_text: "x".to_owned(),
        }],
    };
    assert!(validate_workspace_edit(&LspWorkspaceEdit {
        files: vec![edit(&abs_path("a.py").display().to_string())]
    })
    .is_ok());
    assert!(validate_workspace_edit(&LspWorkspaceEdit {
        files: vec![edit("relative.py")]
    })
    .is_err());
    assert!(validate_workspace_edit(&LspWorkspaceEdit {
        files: vec![
            edit(&abs_path("a.py").display().to_string()),
            edit(&abs_path("a.py").display().to_string())
        ]
    })
    .is_err());
    /* Canonical duplicates over IPC: different spellings of
     * one file are still one file listed twice. */
    assert!(validate_workspace_edit(&LspWorkspaceEdit {
        files: vec![
            edit(&abs_path("a.py").display().to_string()),
            edit(&abs_path("./a.py").display().to_string())
        ]
    })
    .is_err());
    assert!(validate_workspace_edit(&LspWorkspaceEdit {
        files: vec![
            edit(&abs_path("a.py").display().to_string()),
            edit(&abs_path("sub/../a.py").display().to_string())
        ]
    })
    .is_err());
}

#[cfg(unix)]
#[test]
fn canonical_key_resolves_dotdot_through_symlinks() {
    /* `link/../a.py` names the file beside the link
     * target, not beside the link: the `..` resolves
     * through the symlink even when the leaf does not
     * exist yet. */
    let temp_guard_31 = tempfile::tempdir().unwrap();
    let root = temp_guard_31.path();
    std::fs::create_dir_all(root.join("outside/deep")).unwrap();
    std::fs::create_dir_all(root.join("ws")).unwrap();
    std::os::unix::fs::symlink(root.join("outside/deep"), root.join("ws/link")).unwrap();
    assert_eq!(
        canonical_path_key(&root.join("ws/link/../a.py")),
        canonical_path_key(&root.join("outside/a.py"))
    );
    assert_ne!(
        canonical_path_key(&root.join("ws/link/../a.py")),
        canonical_path_key(&root.join("ws/a.py"))
    );
}

#[test]
fn code_actions_normalize_every_shape() {
    let result = json!([
        {
            "title": "Organize imports",
            "kind": "source.organizeImports",
            "isPreferred": true,
            "edit": { "changes": { file_uri("a.py"): [text_edit(0, 0, 1, "x")] } }
        },
        {
            "title": "Extract function",
            "kind": "refactor.extract",
            "data": { "id": 7 }
        },
        { "title": "Run fix", "command": "pyright.fix", "arguments": [1] },
        {
            "title": "Unavailable fix",
            "kind": "quickfix",
            "disabled": { "reason": "not applicable" }
        },
        {
            "title": "File move",
            "kind": "refactor",
            "edit": { "documentChanges": [{ "kind": "create", "uri": file_uri("b.py") }] }
        },
        { "title": "   ", "kind": "quickfix" },
        "not an action"
    ]);
    let actions = normalize_code_actions(&result);
    assert_eq!(actions.len(), 5);
    assert!(actions[0].is_preferred);
    assert!(actions[0].edit.is_some());
    assert_eq!(actions[1].data, Some(json!({ "id": 7 })));
    assert_eq!(actions[2].command.as_ref().unwrap().command, "pyright.fix");
    assert_eq!(
        actions[3].disabled_reason.as_deref(),
        Some("not applicable")
    );
    /* The unappliable edit stays visible with its reason. */
    assert!(actions[4].edit.is_none());
    assert!(actions[4]
        .disabled_reason
        .as_deref()
        .is_some_and(|reason| reason.contains("does not apply")));
    assert!(normalize_code_actions(&Value::Null).is_empty());
    let many = Value::Array(vec![json!({ "title": "Fix", "kind": "quickfix" }); 500]);
    assert_eq!(normalize_code_actions(&many).len(), 100);
}

#[test]
fn code_action_with_edit_and_command_keeps_both() {
    let result = json!([{
        "title": "Fix and organize",
        "kind": "source.fixAll",
        "edit": { "changes": { file_uri("a.py"): [text_edit(0, 0, 1, "x")] } },
        "command": { "title": "Organize", "command": "pyright.organize", "arguments": [] }
    }]);
    let actions = normalize_code_actions(&result);
    assert_eq!(actions.len(), 1);
    assert!(actions[0].edit.is_some());
    assert_eq!(
        actions[0].command.as_ref().unwrap().command,
        "pyright.organize"
    );
    assert!(actions[0].disabled_reason.is_none());
}

#[test]
fn code_action_with_broken_half_is_disabled_not_halved() {
    /* Unappliable edit + runnable command: disabled with
     * the reason, never run as command-only. */
    let result = json!([{
        "title": "Move and run",
        "kind": "refactor",
        "edit": { "documentChanges": [{ "kind": "create", "uri": file_uri("b.py") }] },
        "command": { "title": "Run", "command": "pyright.fix", "arguments": [] }
    }, {
        /* Runnable edit + uncarriable command: likewise. */
        "title": "Fix and run",
        "kind": "quickfix",
        "edit": { "changes": { file_uri("a.py"): [text_edit(0, 0, 1, "x")] } },
        "command": { "title": "Run", "command": "", "arguments": [] }
    }, {
        /* Bare command that cannot be carried stays listed. */
        "title": "Huge",
        "command": "pyright.huge",
        "arguments": ["x".repeat(70_000)]
    }]);
    let actions = normalize_code_actions(&result);
    assert_eq!(actions.len(), 3);
    assert!(actions[0]
        .disabled_reason
        .as_deref()
        .is_some_and(|reason| reason.contains("does not apply")));
    assert!(actions[1]
        .disabled_reason
        .as_deref()
        .is_some_and(|reason| reason.contains("command")));
    assert!(actions[2].disabled_reason.is_some());
}

#[test]
fn signature_help_normalizes_and_clamps() {
    let result = json!({
        "signatures": [{
            "label": "greet(name: str, punct: str = '!') -> str",
            "documentation": { "kind": "markdown", "value": "Greets." },
            "parameters": [
                { "label": [6, 15] },
                { "label": "punct: str = '!'", "documentation": "Ending." }
            ]
        }],
        "activeSignature": 9,
        "activeParameter": 9
    });
    let help = normalize_signature_help(&result).unwrap();
    assert_eq!(help.active_signature, 0);
    assert_eq!(help.active_parameter, Some(1));
    let signature = &help.signatures[0];
    assert_eq!(signature.parameters[0].label, "name: str");
    assert_eq!(signature.parameters[0].start, Some(6));
    assert_eq!(signature.parameters[1].start, Some(17));
    /* Explicit null active parameter highlights nothing. */
    let mut nulled = result;
    nulled["activeParameter"] = Value::Null;
    assert_eq!(
        normalize_signature_help(&nulled).unwrap().active_parameter,
        None
    );
    assert!(normalize_signature_help(&Value::Null).is_none());
    assert!(normalize_signature_help(&json!({ "signatures": [] })).is_none());
    /* Hostile offsets do not panic or slice mid-character. */
    let hostile = json!({ "signatures": [{
        "label": "f(\u{1F600})",
        "parameters": [{ "label": [2, 999_999] }, { "label": [3, 2] }]
    }]});
    let help = normalize_signature_help(&hostile).unwrap();
    assert_eq!(help.signatures[0].parameters.len(), 2);
}

#[test]
fn references_preview_uses_current_text() {
    let result = json!([{
        "uri": file_uri("main.py"),
        "range": {
            "start": { "line": 0, "character": 3 },
            "end": { "line": 0, "character": 8 }
        }
    }]);
    let locations = normalize_locations(
        &result,
        Some((abs_path("main.py").as_path(), "a\u{1F600}greet()")),
    );
    assert_eq!(locations.len(), 1);
    /* Emoji is two UTF-16 units, one editor column. */
    assert_eq!(locations[0].column, 2);
    assert_eq!(locations[0].end_column, 7);
    assert!(locations[0]
        .preview
        .as_deref()
        .is_some_and(|preview| preview.contains("greet")));
}

#[test]
fn prepared_edits_apply_as_one_transaction() {
    let mut document = Document::untitled();
    document.insert(0, "old = 1\nprint(old)\n").unwrap();
    let edits = vec![
        LspTextEdit {
            line: 0,
            column: 0,
            end_line: 0,
            end_column: 3,
            new_text: "new".to_owned(),
        },
        LspTextEdit {
            line: 1,
            column: 6,
            end_line: 1,
            end_column: 9,
            new_text: "new".to_owned(),
        },
    ];
    let (transaction, count) = prepare_edits(&mut document, &edits).unwrap();
    assert_eq!(count, 2);
    document.apply_transaction(&transaction).unwrap();
    assert_eq!(document.table().text().unwrap(), "new = 1\nprint(new)\n");
    /* One undo restores the whole rename. */
    assert!(document.undo().unwrap());
    assert_eq!(document.table().text().unwrap(), "old = 1\nprint(old)\n");
}

#[test]
fn prepared_edits_refuse_stale_and_overlapping_ranges() {
    let mut document = Document::untitled();
    document.insert(0, "abc\n").unwrap();
    let edit = |start: usize, end: usize| LspTextEdit {
        line: 0,
        column: start,
        end_line: 0,
        end_column: end,
        new_text: "x".to_owned(),
    };
    assert!(prepare_edits(&mut document, &[edit(0, 99)]).is_err());
    assert!(prepare_edits(&mut document, &[edit(0, 2), edit(1, 3)]).is_err());
    let past_end = LspTextEdit {
        line: 9,
        column: 0,
        end_line: 9,
        end_column: 1,
        new_text: "x".to_owned(),
    };
    assert!(prepare_edits(&mut document, &[past_end]).is_err());
    /* A no-op edit prepares to nothing and does not dirty. */
    let noop = LspTextEdit {
        new_text: "abc".to_owned(),
        ..edit(0, 3)
    };
    let (transaction, count) = prepare_edits(&mut document, &[noop]).unwrap();
    assert_eq!(count, 0);
    assert_eq!(transaction.len(), 0);
}

#[test]
fn prepared_edits_refuse_max_line_without_overflow() {
    /* A hostile line number at usize::MAX must refuse with
     * a message, not overflow computing line + 1 for it. */
    let mut document = Document::untitled();
    document.insert(0, "abc\n").unwrap();
    let edit = LspTextEdit {
        line: usize::MAX,
        column: 0,
        end_line: usize::MAX,
        end_column: 1,
        new_text: "x".to_owned(),
    };
    let error = prepare_edits(&mut document, &[edit]).unwrap_err();
    assert!(error.contains("outside the document"), "{error}");
}
