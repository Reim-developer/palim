/// The fake server script: on `didOpen` it sends an
/// unsolicited `workspace/applyEdit` (no command waiting),
/// and during `executeCommand` a solicited one, recording
/// in the marker file whether the client answered each
/// truthfully.
#[cfg(unix)]
fn fake_server_script(root: &std::path::Path, marker: &std::path::Path) -> String {
    const SCRIPT: &str = r#"#!/usr/bin/env python3
import json, sys
def read():
    length = None
    while True:
        line = sys.stdin.buffer.readline().decode().strip()
        if not line:
            break
        if line.lower().startswith("content-length:"):
            length = int(line.split(":")[1])
    return json.loads(sys.stdin.buffer.read(length))
def send(obj):
    body = json.dumps(obj).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()
queued = []
def read_answer():
    # Notifications (didChange) and even the executeCommand
    # request can arrive while an applyEdit answer is owed;
    # queue requests, drop notifications, return the answer.
    while True:
        message = read()
        if "result" in message:
            return message
        if message.get("method") == "workspace/executeCommand":
            queued.append(message)
def apply_edit(request_id, new_text):
    uri = "file://" + __ROOT__ + "/main.py"
    send({"jsonrpc": "2.0", "id": request_id, "method": "workspace/applyEdit",
          "params": {"edit": {"changes": {uri: [{
              "range": {"start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 1}},
              "newText": new_text}]}}}})
    answer = read_answer()
    with open(__MARKER__, "a") as log:
        log.write(str(answer["result"]["applied"]) + "\n")
while True:
    message = queued.pop(0) if queued else read()
    method = message.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})
    elif method == "textDocument/didOpen":
        # No command is waiting for an edit here.
        apply_edit(98, "stale")
    elif method == "workspace/executeCommand":
        apply_edit(99, "y")
        send({"jsonrpc": "2.0", "id": message["id"], "result": None})
"#;
    SCRIPT
        .replace("__ROOT__", &format!("{:?}", root.display().to_string()))
        .replace("__MARKER__", &format!("{:?}", marker.display().to_string()))
}

/// The unsolicited edit must be refused promptly, must not
/// block the reader, and must not be picked up by the later
/// command; the solicited one must apply and be answered
/// `applied: true`.
#[cfg(unix)]
#[test]
fn unsolicited_apply_edit_is_refused_and_solicited_one_applies() {
    use super::manager::LspManager;
    use super::types::Snapshot;
    use std::os::unix::fs::PermissionsExt;

    let _env_guard = super::PYRIGHT_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let root = std::env::temp_dir().join(format!("palim-lsp-fake-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let marker = root.join("applied.txt");
    let script = root.join("fake-server.py");
    std::fs::write(&script, fake_server_script(&root, &marker)).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("PALIM_PYRIGHT_LANGSERVER", &script);
    let manager = LspManager::default();
    let snapshot = Snapshot {
        path: root.join("main.py"),
        text: "x = 1\n".to_owned(),
    };
    let started = std::time::Instant::now();
    manager.sync(&snapshot).unwrap();
    assert_eq!(manager.open_version(&snapshot.path), Some(1));
    /* Unchanged re-sync neither bumps the version nor
     * re-sends; changed text bumps it exactly once. */
    manager.sync(&snapshot).unwrap();
    assert_eq!(manager.open_version(&snapshot.path), Some(1));
    let changed = Snapshot {
        path: root.join("main.py"),
        text: "x = 2\n".to_owned(),
    };
    manager.sync(&changed).unwrap();
    assert_eq!(manager.open_version(&changed.path), Some(2));

    /* Wait until the unsolicited edit has been answered
     * before issuing the command, so the two phases cannot
     * race: an edit arriving inside the command's window
     * would legitimately be attributed to it. The answer
     * must come promptly, not after a reader block. */
    let answer_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::fs::read_to_string(&marker).unwrap_or_default() != "False\n" {
        assert!(
            std::time::Instant::now() < answer_deadline,
            "unsolicited applyEdit was not refused promptly"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    let mut applied: Vec<String> = Vec::new();
    let outcome = manager.execute_command(&changed, "fake.fix", None, &mut |edit| {
        for file in &edit.files {
            for text_edit in &file.edits {
                applied.push(text_edit.new_text.clone());
            }
        }
        Ok(())
    });
    std::env::remove_var("PALIM_PYRIGHT_LANGSERVER");
    outcome.unwrap();
    /* Only the solicited edit landed, and the whole exchange
     * took far less than the old 30s reader block. */
    assert_eq!(applied, vec!["y".to_owned()]);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "unsolicited applyEdit blocked the reader: {:?}",
        started.elapsed()
    );
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "False\nTrue\n");
    let _ = std::fs::remove_dir_all(&root);
}
