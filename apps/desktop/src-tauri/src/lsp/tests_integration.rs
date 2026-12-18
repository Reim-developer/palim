use super::features::CodeActionRange;
use super::manager::LspManager;
use super::types::Snapshot;
use std::time::Duration;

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
    let references = manager
        .references(&snapshot, 4, 11, "message = greet(\"palim\")")
        .unwrap();
    assert!(
        references.len() >= 2,
        "pyright references: {}",
        references.len()
    );
    let prepared = manager
        .prepare_rename(&snapshot, 4, 11, "message = greet(\"palim\")")
        .unwrap();
    assert!(prepared.is_some(), "pyright prepareRename missing");
    let renamed = manager
        .rename(&snapshot, 4, 11, "message = greet(\"palim\")", "salute")
        .unwrap();
    assert_eq!(renamed.files.len(), 1);
    assert!(renamed.files[0].edits.len() >= 2);
    let signature = manager
        .signature_help(&snapshot, 4, 16, "message = greet(\"palim\")")
        .unwrap();
    assert!(
        signature.is_some_and(|help| help.signatures[0].label.contains("name")),
        "pyright signature help missing"
    );
    let actions = manager
        .code_actions(
            &snapshot,
            &CodeActionRange {
                start_line: 5,
                start_column: 6,
                start_text: "bad = undefined_name".to_owned(),
                end_line: 5,
                end_column: 20,
                end_text: "bad = undefined_name".to_owned(),
            },
        )
        .unwrap();
    let _ = actions; /* Pyright may offer none here. */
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
    let references = manager
        .references(
            &snapshot,
            3,
            25,
            "const message: number = greet(\"palim\");",
        )
        .unwrap();
    assert!(
        references.len() >= 2,
        "vtsls references: {}",
        references.len()
    );
    let renamed = manager
        .rename(
            &snapshot,
            3,
            25,
            "const message: number = greet(\"palim\");",
            "salute",
        )
        .unwrap();
    assert!(
        renamed
            .files
            .iter()
            .map(|file| file.edits.len())
            .sum::<usize>()
            >= 2
    );
    let signature = manager
        .signature_help(
            &snapshot,
            3,
            31,
            "const message: number = greet(\"palim\");",
        )
        .unwrap();
    assert!(
        signature.is_some_and(|help| help.signatures[0].label.contains("greet")),
        "vtsls signature help missing"
    );
    let actions = manager
        .code_actions(
            &snapshot,
            &CodeActionRange {
                start_line: 3,
                start_column: 6,
                start_text: "const message: number = greet(\"palim\");".to_owned(),
                end_line: 3,
                end_column: 13,
                end_text: "const message: number = greet(\"palim\");".to_owned(),
            },
        )
        .unwrap();
    assert!(!actions.is_empty(), "vtsls code actions missing");
    if let Some(action) = actions.iter().find(|action| {
        action.data.is_some() && action.kind.as_deref() == Some("source.organizeImports")
    }) {
        let resolved = manager.resolve_code_action(&snapshot, action).unwrap();
        assert!(
            resolved.edit.is_some() || resolved.command.is_some(),
            "vtsls resolved action has no edit or command"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
