use super::features::CodeActionRange;
use super::manager::LspManager;
use super::types::Snapshot;
use std::time::Duration;

/// Whether a server binary is discoverable the same way
/// the manager discovers it: the env override when set,
/// else the binary name on PATH.
fn server_available(env_override: &str, binary: &str) -> bool {
    if let Ok(path) = std::env::var(env_override) {
        return std::path::Path::new(&path).is_file();
    }
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(binary).is_file())
}

/// Scratch project root for one server scenario.
fn scratch_root(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("palim-lsp-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
    std::fs::write(root.join("package.json"), "{ \"name\": \"demo\" }").unwrap();
    root
}

/// Whether the live gate must run: CI sets
/// `PALIM_REQUIRE_LSP_SERVERS=1` after installing the
/// servers, turning a missing server into a failure
/// instead of a skip the summary never shows.
fn require_servers() -> bool {
    std::env::var_os("PALIM_REQUIRE_LSP_SERVERS").is_some_and(|value| value != "0")
}

/// Real Pyright round trip. Runs in the normal gate
/// wherever the server is installed; skips with a message
/// where it is not, so the gate never silently pretends
/// the live path was exercised. With
/// `PALIM_REQUIRE_LSP_SERVERS=1` the skip is a failure.
#[test]
#[allow(clippy::too_many_lines)] // One end-to-end scenario.
fn real_pyright_answers() {
    let _env_guard = super::PYRIGHT_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !server_available("PALIM_PYRIGHT_LANGSERVER", "pyright-langserver") {
        assert!(
            !require_servers(),
            "PALIM_REQUIRE_LSP_SERVERS is set but pyright-langserver is not installed"
        );
        eprintln!("skipping real_pyright_answers: pyright-langserver not found");
        return;
    }
    let root = scratch_root("pyright");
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

    let _ = std::fs::remove_dir_all(&root);
}

/// Real vtsls round trip, with the same discovery rule as
/// the Pyright scenario.
#[test]
#[allow(clippy::too_many_lines)] // One end-to-end scenario.
fn real_vtsls_answers() {
    if !server_available("PALIM_VTSLS", "vtsls") {
        assert!(
            !require_servers(),
            "PALIM_REQUIRE_LSP_SERVERS is set but vtsls is not installed"
        );
        eprintln!("skipping real_vtsls_answers: vtsls not found");
        return;
    }
    let root = scratch_root("vtsls");
    let manager = LspManager::default();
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
