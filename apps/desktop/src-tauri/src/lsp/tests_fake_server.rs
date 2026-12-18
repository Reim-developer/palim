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

    let temp_guard_22 = tempfile::tempdir().unwrap();
    let root = temp_guard_22.path().to_path_buf();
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
}

/// Installs a fake Pyright script for one test. The caller
/// holds `PYRIGHT_ENV_LOCK` and removes the env var when
/// done, as in the test above.
#[cfg(unix)]
fn install_fake_server(root: &std::path::Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("fake-server.py");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("PALIM_PYRIGHT_LANGSERVER", &path);
}

/// Shared fake-server framing helpers, prepended to each
/// script below.
#[cfg(unix)]
const FAKE_PRELUDE: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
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
def send_raw(data):
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()
"#;

/// One malformed framed message is skipped and the session
/// carries on; broken framing after it terminates the
/// session visibly (pending request fails with the reason,
/// the child is killed, status says why) and the next
/// request respawns a fresh server instead of timing out
/// against the wedged one forever.
#[cfg(unix)]
#[test]
fn malformed_message_skips_and_broken_framing_terminates_and_respawns() {
    use super::manager::LspManager;
    use super::types::Snapshot;

    let _env_guard = super::PYRIGHT_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let marker = root.join("pids.txt");
    let script = format!(
        "{FAKE_PRELUDE}{}",
        r#"
runs = 0
if os.path.exists(__MARKER__):
    runs = len(open(__MARKER__).readlines())
with open(__MARKER__, "a") as log:
    log.write(str(os.getpid()) + "\n")
while True:
    message = read()
    method = message.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})
    elif method == "textDocument/didOpen" and runs == 0:
        # Framed, but the body is not JSON.
        send_raw(b"Content-Length: 8\r\n\r\nnot json")
    elif method == "textDocument/hover":
        if runs == 0:
            # Broken framing, then stay alive: the client
            # must terminate this process, not wait on it.
            send_raw(b"nonsense without a colon\r\n\r\n")
            time.sleep(60)
        else:
            send({"jsonrpc": "2.0", "id": message["id"],
                  "result": {"contents": {"kind": "plaintext", "value": "recovered"}}})
"#
        .replace("__MARKER__", &format!("{:?}", marker.display().to_string()))
    );
    install_fake_server(&root, &script);
    let manager = LspManager::default();
    let snapshot = Snapshot {
        path: root.join("main.py"),
        text: "x = 1\n".to_owned(),
    };
    manager.sync(&snapshot).unwrap();

    let started = std::time::Instant::now();
    let Err(error) = manager.hover(&snapshot, 0, 0, "x = 1") else {
        panic!("broken framing must fail the pending request");
    };
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "pending request hung instead of failing: {:?}",
        started.elapsed()
    );
    assert!(error.contains("malformed"), "{error}");
    assert!(error.contains("session terminated"), "{error}");

    let status = manager.status(Some(&snapshot.path));
    assert_eq!(status.state, "starting");
    assert!(status.message.contains("malformed"), "{}", status.message);
    assert!(
        status.message.contains("restarting on the next request"),
        "{}",
        status.message
    );

    /* The wedged child was killed, not left running. */
    let first_pid: i32 = std::fs::read_to_string(&marker)
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let kill_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::path::Path::new(&format!("/proc/{first_pid}")).exists() {
        assert!(
            std::time::Instant::now() < kill_deadline,
            "terminated server process {first_pid} is still alive"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    /* The next request respawns and works. */
    let hover = manager.hover(&snapshot, 0, 0, "x = 1").unwrap();
    std::env::remove_var("PALIM_PYRIGHT_LANGSERVER");
    assert_eq!(hover.unwrap().text, "recovered");
    assert_eq!(manager.status(Some(&snapshot.path)).state, "ready");
    assert_eq!(std::fs::read_to_string(&marker).unwrap().lines().count(), 2);
}

/// A server that stops reading stdin: sends queue on the
/// writer thread up to a bound, then fail with a stated
/// reason and terminate the session, instead of one caller
/// blocking forever on the pipe while holding a lock every
/// other sender queues behind.
#[cfg(unix)]
#[test]
fn server_that_stops_reading_input_fails_sends_and_terminates() {
    use super::manager::LspManager;
    use super::types::Snapshot;

    let _env_guard = super::PYRIGHT_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let script = format!(
        "{FAKE_PRELUDE}{}",
        r#"
while True:
    message = read()
    if message.get("method") == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})
        # Never read stdin again.
        time.sleep(60)
"#
    );
    install_fake_server(&root, &script);
    let manager = LspManager::default();
    let started = std::time::Instant::now();
    let mut failure = None;
    for index in 0..80 {
        let snapshot = Snapshot {
            path: root.join("main.py"),
            text: format!("x = {index}\n{}", "a".repeat(1_000_000)),
        };
        if let Err(error) = manager.sync(&snapshot) {
            failure = Some(error);
            break;
        }
    }
    std::env::remove_var("PALIM_PYRIGHT_LANGSERVER");
    let failure = failure.expect("a full input queue must eventually fail the send");
    assert!(failure.contains("stopped reading input"), "{failure}");
    assert!(failure.contains("session terminated"), "{failure}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "send blocked unboundedly: {:?}",
        started.elapsed()
    );
    let status = manager.status(Some(&root.join("main.py")));
    assert_eq!(status.state, "starting");
    assert!(
        status.message.contains("stopped reading input"),
        "{}",
        status.message
    );
}

/// The apply-blocking fake server: two edits and a
/// diagnostics publish during `executeCommand`, hover
/// answered while the edits are unanswered.
#[cfg(unix)]
fn apply_blocking_script(root: &std::path::Path, marker: &std::path::Path) -> String {
    format!(
        "{FAKE_PRELUDE}{}",
        r#"
def apply_edit(request_id, new_text):
    uri = "file://" + __ROOT__ + "/main.py"
    send({"jsonrpc": "2.0", "id": request_id, "method": "workspace/applyEdit",
          "params": {"edit": {"changes": {uri: [{
              "range": {"start": {"line": 0, "character": 0},
                        "end": {"line": 0, "character": 1}},
              "newText": new_text}]}}}})
answers = 0
while True:
    message = read()
    method = message.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})
    elif method == "workspace/executeCommand":
        apply_edit(99, "y")
        apply_edit(100, "z")
        uri = "file://" + __ROOT__ + "/main.py"
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
              "params": {"uri": uri, "diagnostics": [{
                  "range": {"start": {"line": 0, "character": 0},
                            "end": {"line": 0, "character": 1}},
                  "severity": 1, "message": "behind the edit"}]}})
        execute_id = message["id"]
    elif method == "textDocument/hover":
        send({"jsonrpc": "2.0", "id": message["id"],
              "result": {"contents": {"kind": "plaintext", "value": "hover-ok"}}})
    elif "result" in message:
        with open(__MARKER__, "a") as log:
            log.write(str(message["result"]["applied"]) + "\n")
        answers += 1
        if answers == 2:
            send({"jsonrpc": "2.0", "id": execute_id, "result": None})
"#
        .replace("__ROOT__", &format!("{:?}", root.display().to_string()))
        .replace("__MARKER__", &format!("{:?}", marker.display().to_string()))
    )
}

/// While an apply-edit is being applied (here: deliberately
/// blocked), the reader keeps dispatching: diagnostics
/// behind the edit are stored and a hover is answered. Two
/// edits sent back to back queue in order and both land.
#[cfg(unix)]
#[test]
fn apply_edit_does_not_block_the_reader() {
    use super::manager::LspManager;
    use super::types::Snapshot;
    use std::sync::{mpsc, Arc};

    let _env_guard = super::PYRIGHT_ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_path_buf();
    let marker = root.join("applied.txt");
    let script = apply_blocking_script(&root, &marker);
    install_fake_server(&root, &script);
    let manager = Arc::new(LspManager::default());
    let snapshot = Snapshot {
        path: root.join("main.py"),
        text: "x = 1\n".to_owned(),
    };
    manager.sync(&snapshot).unwrap();

    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let command_manager = Arc::clone(&manager);
    let command_snapshot = Snapshot {
        path: root.join("main.py"),
        text: "x = 1\n".to_owned(),
    };
    let command = std::thread::spawn(move || {
        let mut applied: Vec<String> = Vec::new();
        let mut first = true;
        let outcome =
            command_manager.execute_command(&command_snapshot, "fake.fix", None, &mut |edit| {
                for file in &edit.files {
                    for text_edit in &file.edits {
                        applied.push(text_edit.new_text.clone());
                    }
                }
                if first {
                    first = false;
                    let _ = started_tx.send(());
                    /* Block the apply until the test has
                     * proven the reader is still live. */
                    let _ = release_rx.recv_timeout(std::time::Duration::from_secs(15));
                }
                Ok(())
            });
        (outcome, applied)
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("apply-edit never reached the command thread");

    /* Diagnostics sent behind the blocked edit are stored. */
    let diagnostics_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let diagnostics = manager.diagnostics(&snapshot.path, &|_| "x = 1".to_owned());
        if diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("behind the edit"))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < diagnostics_deadline,
            "diagnostics behind a blocked apply-edit were not dispatched"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    /* And a request is answered while the apply is blocked. */
    let hover_started = std::time::Instant::now();
    let hover = manager.hover(&snapshot, 0, 0, "x = 1").unwrap();
    assert_eq!(hover.unwrap().text, "hover-ok");
    assert!(
        hover_started.elapsed() < std::time::Duration::from_secs(5),
        "hover queued behind a blocked apply-edit: {:?}",
        hover_started.elapsed()
    );

    let _ = release_tx.send(());
    let (outcome, applied) = command.join().unwrap();
    std::env::remove_var("PALIM_PYRIGHT_LANGSERVER");
    outcome.unwrap();
    assert_eq!(applied, vec!["y".to_owned(), "z".to_owned()]);
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "True\nTrue\n");
}
