use super::*;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::sync::Arc;

#[cfg(unix)]
#[test]
fn session_runs_commands_and_reports_exit() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    assert_eq!(info.label, "sh");
    manager
        .write(info.id, "printf 'palim-terminal-ok\\n'\n")
        .unwrap();
    manager.write(info.id, "exit 3\n").unwrap();
    let (output, exit) = wait_for_exit(&manager, &receiver, info.id);
    assert!(output.contains("palim-terminal-ok"), "output: {output}");
    assert_eq!(exit.code, Some(3));
    assert_eq!(exit.signal, None);
    // Writing after exit and resizing after exit are defined:
    // write errors, resize is a no-op.
    assert!(manager.write(info.id, "echo late\n").is_err());
    manager.resize(info.id, 0, u16::MAX).unwrap();
    manager.close(info.id).unwrap();
    // Closing twice and touching an unknown session error.
    assert!(manager.close(info.id).is_err());
    assert!(manager.write(999_999, "x").is_err());
    assert!(manager.resize(999_999, 80, 24).is_err());
}

#[cfg(unix)]
#[test]
fn session_starts_in_the_requested_folder() {
    let temp_guard_23 = tempfile::tempdir().unwrap();
    let directory = temp_guard_23.path().to_path_buf();
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager.spawn(&sh_request(&directory), sink).unwrap();
    manager.write(info.id, "pwd\n").unwrap();
    manager.write(info.id, "exit\n").unwrap();
    let (output, exit) = wait_for_exit(&manager, &receiver, info.id);
    assert_eq!(exit.code, Some(0));
    let expected = directory.canonicalize().unwrap().display().to_string();
    assert!(output.contains(&expected), "output: {output}");
    manager.close(info.id).unwrap();
}

#[cfg(unix)]
#[test]
fn missing_shell_and_missing_cwd_fail_plainly() {
    let manager = TerminalManager::default();
    let (sink, _receiver) = collect_sink();
    let mut request = sh_request(&std::env::temp_dir());
    request.shell = Some("/palim-no-such-shell-xyz".to_owned());
    let error = manager.spawn(&request, Arc::clone(&sink)).unwrap_err();
    assert!(error.contains("could not start shell"), "error: {error}");
    let mut request = sh_request(Path::new("/palim-no-such-folder-xyz"));
    request.shell = Some("/bin/sh".to_owned());
    let error = manager.spawn(&request, sink).unwrap_err();
    assert!(error.contains("does not exist"), "error: {error}");
}

#[cfg(unix)]
#[test]
fn close_kills_a_running_session() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager.write(info.id, "sleep 60\n").unwrap();
    manager.close(info.id).unwrap();
    /* The session is gone at once; delivery is cancelled
     * rather than reporting an exit to a closed tab. */
    assert!(manager.write(info.id, "echo late\n").is_err());
    assert!(manager.close(info.id).is_err());
    let _ = receiver;
}

#[test]
fn oversized_input_is_refused_not_truncated() {
    let manager = TerminalManager::default();
    let (sink, _receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    let huge = "x".repeat(MAX_INPUT_BYTES + 1);
    assert!(manager.write(info.id, &huge).is_err());
    manager.close(info.id).unwrap();
}
#[cfg(unix)]
#[test]
fn signal_exit_names_the_signal() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager
        .write(info.id, "exec /bin/sh -c 'kill -TERM $$'\n")
        .unwrap();
    let (_output, exit) = wait_for_exit(&manager, &receiver, info.id);
    assert_eq!(exit.code, None);
    assert!(exit.signal.is_some(), "exit: {exit:?}");
    manager.close(info.id).unwrap();
}

/* The grandchild tests below are Linux-only. Session-wide
 * cleanup there scans /proc and signals every member; on
 * other Unix platforms only the leader's process group is
 * reachable (see process.rs), and the pseudo-terminal may
 * report end-of-output when the leader exits even while a
 * grandchild still holds it, as macOS does. Asserting the
 * Linux guarantee on macOS would test the platform, not
 * this code. */
#[cfg(target_os = "linux")]
#[test]
fn grandchild_output_after_shell_exit_is_delivered() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager
        .write(
            info.id,
            "(sleep 1; printf 'late-grand''child\\n') & exit 5\n",
        )
        .unwrap();
    let mut order: Vec<&str> = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while order.len() < 2 {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out: {order:?}");
        match receiver.recv_timeout(remaining) {
            Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                manager.acknowledge(id, seq);
                if String::from_utf8_lossy(&data).contains("late-grandchild")
                    && !order.contains(&"output")
                {
                    order.push("output");
                }
            }
            Ok(TerminalEvent::Exit { id, exit }) if id == info.id => {
                assert_eq!(exit.code, Some(5));
                if !order.contains(&"exit") {
                    order.push("exit");
                }
            }
            Ok(_) => {}
            Err(error) => panic!("event channel failed: {error}"),
        }
    }
    assert_eq!(order, vec!["exit", "output"]);
    manager.close(info.id).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn close_terminates_a_hup_resistant_grandchild() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager
        .write(
            info.id,
            "(trap '' HUP; sleep 60) & echo grand''child:$!; wait\n",
        )
        .unwrap();
    let output = wait_for_output(&manager, &receiver, info.id, "grandchild:");
    let pid: i32 = output
        .split("grandchild:")
        .nth(1)
        .and_then(|rest| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .expect("grandchild pid in output");
    manager.close(info.id).unwrap();
    /* SIGHUP is trapped, so SIGKILL after the grace period
     * must end the grandchild. */
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        // SAFETY: signal 0 only probes existence.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if !alive {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "grandchild {pid} survived close"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
#[test]
fn close_all_for_exit_skips_the_grace_when_all_exited() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager.write(info.id, "exit 0\n").unwrap();
    let (_output, exit) = wait_for_exit(&manager, &receiver, info.id);
    assert_eq!(exit.code, Some(0));
    let started = std::time::Instant::now();
    manager.close_all_for_exit();
    assert!(
        started.elapsed() < TERMINATE_GRACE,
        "grace was not skipped: {:?}",
        started.elapsed()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn close_all_for_exit_kills_a_hup_resistant_grandchild() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager
        .write(
            info.id,
            "(trap '' HUP; sleep 60) & echo grand''child:$!; wait\n",
        )
        .unwrap();
    let output = wait_for_output(&manager, &receiver, info.id, "grandchild:");
    let pid: i32 = output
        .split("grandchild:")
        .nth(1)
        .and_then(|rest| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .expect("grandchild pid in output");
    manager.close_all_for_exit();
    /* SIGKILL is sent before returning; reaping the
     * grandchild is its new parent's work, so poll. */
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        // SAFETY: signal 0 only probes existence.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if !alive {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "grandchild {pid} survived close_all_for_exit"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn close_then_quit_within_the_grace_kills_a_hup_resistant_grandchild() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager
        .write(
            info.id,
            "(trap '' HUP; sleep 60) & echo grand''child:$!; wait\n",
        )
        .unwrap();
    let output = wait_for_output(&manager, &receiver, info.id, "grandchild:");
    let pid: i32 = output
        .split("grandchild:")
        .nth(1)
        .and_then(|rest| {
            rest.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse()
                .ok()
        })
        .expect("grandchild pid in output");
    /* Close the tab and quit at once, well within the
     * grace period: the pending escalation is tracked,
     * and close_all_for_exit finishes it instead of the
     * detached thread dying with the process. */
    manager.close(info.id).unwrap();
    assert_eq!(manager.registry.lock().unwrap().pending.len(), 1);
    manager.close_all_for_exit();
    assert!(manager.registry.lock().unwrap().pending.is_empty());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        // SAFETY: signal 0 only probes existence.
        let alive = unsafe { libc::kill(pid, 0) } == 0;
        if !alive {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "grandchild {pid} survived close then quit"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
#[test]
fn concurrent_spawns_cannot_race_past_the_cap() {
    let manager = Arc::new(TerminalManager::default());
    let (sink, _receiver) = collect_sink();
    let mut handles = Vec::new();
    for _ in 0..MAX_SESSIONS * 2 {
        let manager = Arc::clone(&manager);
        let sink = Arc::clone(&sink);
        handles.push(std::thread::spawn(move || {
            let request = SpawnRequest {
                shell: Some("/bin/sh".to_owned()),
                args: vec!["-c".to_owned(), "sleep 30".to_owned()],
                cwd: Some(std::env::temp_dir().display().to_string()),
                cols: 80,
                rows: 24,
            };
            manager.spawn(&request, sink).map(|info| info.id)
        }));
    }
    let mut opened = Vec::new();
    let mut refused = 0_usize;
    for handle in handles {
        match handle.join().unwrap() {
            Ok(id) => opened.push(id),
            Err(_) => refused += 1,
        }
    }
    assert_eq!(opened.len(), MAX_SESSIONS);
    assert_eq!(refused, MAX_SESSIONS);
    for id in opened {
        manager.close(id).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn failed_spawns_release_their_reservation() {
    let manager = TerminalManager::default();
    let (sink, receiver) = collect_sink();
    let mut request = sh_request(&std::env::temp_dir());
    request.shell = Some("/palim-no-such-shell-xyz".to_owned());
    for _ in 0..MAX_SESSIONS + 4 {
        assert!(manager.spawn(&request, Arc::clone(&sink)).is_err());
    }
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    manager.write(info.id, "exit\n").unwrap();
    let (_output, _exit) = wait_for_exit(&manager, &receiver, info.id);
    manager.close(info.id).unwrap();
}
