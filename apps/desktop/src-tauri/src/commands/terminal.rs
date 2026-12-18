//! Integrated terminal commands.
//!
//! Sessions live in `crate::terminal`; these commands are the
//! thin interface boundary. Output and exit are events, not
//! command results, because a shell produces output on its own
//! schedule. Output bytes travel base64-encoded: terminal output
//! is not guaranteed to be valid UTF-8 in any single chunk.

use std::sync::Arc;

use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};

use crate::state::EditorState;
use crate::terminal::{EventSink, SessionInfo, SpawnRequest, TerminalEvent};

/// Event carrying one bounded chunk of terminal output.
pub const OUTPUT_EVENT: &str = "palim://terminal-output";
/// Event carrying a session exit, once per session.
pub const EXIT_EVENT: &str = "palim://terminal-exit";

#[derive(Clone, Serialize)]
struct OutputPayload {
    id: u64,
    /// Base64 of the raw output bytes in this chunk.
    data: String,
}

#[derive(Clone, Serialize)]
struct ExitPayload {
    id: u64,
    /// Exit code, or `None` when the process died by signal.
    code: Option<u32>,
}

/// Starts a terminal session. `shell` and `args` come from the
/// `terminal.shell` and `terminal.args` settings exactly as
/// configured; `cwd` is the workspace root when one is open.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn terminal_spawn(
    app: AppHandle,
    state: State<'_, EditorState>,
    shell: Option<String>,
    args: Vec<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<SessionInfo, String> {
    let sink: EventSink = Arc::new(move |event| match event {
        TerminalEvent::Output { id, data } => {
            let payload = OutputPayload {
                id,
                data: base64::engine::general_purpose::STANDARD.encode(data),
            };
            let _ = app.emit(OUTPUT_EVENT, payload);
        }
        TerminalEvent::Exit { id, code } => {
            let _ = app.emit(EXIT_EVENT, ExitPayload { id, code });
        }
    });
    state.terminals.spawn(
        &SpawnRequest {
            shell,
            args,
            cwd,
            cols,
            rows,
        },
        sink,
    )
}

/// Writes user input to a session.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn terminal_write(state: State<'_, EditorState>, id: u64, data: &str) -> Result<(), String> {
    state.terminals.write(id, data)
}

/// Resizes a session to the panel's measured size.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn terminal_resize(
    state: State<'_, EditorState>,
    id: u64,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state.terminals.resize(id, cols, rows)
}

/// Closes a session, killing its process when still running.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn terminal_close(state: State<'_, EditorState>, id: u64) -> Result<(), String> {
    state.terminals.close(id)
}
