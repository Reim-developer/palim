pub(super) use super::shell::{clamp_size, default_shell, resolve_cwd, resolve_shell, shell_label};
pub(super) use super::types::{
    ExitInfo, MAX_COLS, MAX_INPUT_BYTES, MAX_ROWS, MAX_SHELL_ARGS, MAX_SHELL_TEXT_BYTES, MIN_COLS,
    MIN_ROWS, OUTPUT_QUEUE_BYTES,
};
#[cfg(unix)]
pub(super) use super::types::{MAX_SESSIONS, OUTPUT_CHUNK_BYTES, OUTPUT_WINDOW_CHUNKS};
use super::*;
pub(super) use std::path::{Path, PathBuf};
pub(super) use std::sync::mpsc::{channel, Receiver};
pub(super) use std::sync::Arc;

mod lifecycle;
mod output;
mod process;
mod shell;

pub(super) fn collect_sink() -> (EventSink, Receiver<TerminalEvent>) {
    let (sender, receiver) = channel();
    let sink: EventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    (sink, receiver)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn wait_for_exit(
    manager: &TerminalManager,
    receiver: &Receiver<TerminalEvent>,
    id: u64,
) -> (String, ExitInfo) {
    let mut output = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for exit");
        match receiver.recv_timeout(remaining) {
            Ok(TerminalEvent::Output {
                id: event_id,
                seq,
                data,
            }) if event_id == id => {
                manager.acknowledge(id, seq);
                output.extend_from_slice(&data);
            }
            Ok(TerminalEvent::Exit { id: event_id, exit }) if event_id == id => {
                return (String::from_utf8_lossy(&output).into_owned(), exit);
            }
            Ok(TerminalEvent::Output {
                id: event_id, seq, ..
            }) => {
                manager.acknowledge(event_id, seq);
            }
            Ok(_) => {}
            Err(error) => panic!("event channel failed: {error}"),
        }
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn wait_for_output(
    manager: &TerminalManager,
    receiver: &Receiver<TerminalEvent>,
    id: u64,
    needle: &str,
) -> String {
    let mut output = String::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !output.contains(needle) {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for {needle}: {output}"
        );
        match receiver.recv_timeout(remaining) {
            Ok(TerminalEvent::Output {
                id: event_id,
                seq,
                data,
            }) => {
                manager.acknowledge(event_id, seq);
                if event_id == id {
                    output.push_str(&String::from_utf8_lossy(&data));
                }
            }
            Ok(_) => {}
            Err(error) => {
                panic!("event channel failed waiting for {needle}: {error}; output: {output}")
            }
        }
    }
    output
}

pub(super) fn sh_request(cwd: &Path) -> SpawnRequest {
    SpawnRequest {
        /* The platform shell: /bin/sh on Unix, the
         * default (PowerShell or cmd) on Windows, where
         * /bin/sh does not exist. Unix tests assert sh
         * behavior; the one cross-platform user only
         * needs a session that starts. */
        shell: if cfg!(windows) {
            None
        } else {
            Some("/bin/sh".to_owned())
        },
        args: Vec::new(),
        cwd: Some(cwd.display().to_string()),
        cols: 80,
        rows: 24,
    }
}
