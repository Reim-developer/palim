//! Integrated terminal sessions over a pseudo-terminal.
//!
//! `portable-pty` owns the platform pseudo-terminal (Unix PTY,
//! Windows `ConPTY`); this module owns the session registry, shell
//! and working-directory resolution, size and input bounds, and
//! output delivery. Input crosses a bounded writer queue and
//! output crosses a bounded byte queue plus an acknowledgement
//! window: the interface acknowledges each output chunk after
//! the emulator has processed it, so a program that produces
//! output faster than the interface consumes it blocks on the
//! pseudo-terminal instead of growing an unbounded queue in
//! either process. No registry lock is held across blocking
//! input or output.
//!
//! The shell is explicit: a configured program and arguments run
//! exactly as configured, with no implicit flags and no
//! trimming. Without a configuration the default is the user's
//! shell from `SHELL` on Unix when it still exists (falling
//! back to `/bin/sh`) and PowerShell on Windows (falling back
//! to an existing `COMSPEC`, then `cmd.exe`).
//!
//! Closing a session terminates its process tree as far as
//! the platform lets it be identified: on Linux every process
//! still in the shell's session (`SIGHUP`, then `SIGKILL`
//! after a grace period), on other Unix platforms the shell's
//! process group while the shell still runs, and on Windows
//! its job object, which a session must join to start at all.
//! A program that starts its own session with `setsid`
//! escapes this cleanup on Unix, as it escapes every
//! terminal's. The same cleanup runs when the application
//! exits, including terminations still in their grace
//! period from tabs closed just before. The leader's start
//! time is recorded at spawn and verified before signalling
//! on Linux, where members are signalled individually
//! through a pidfd and an unverifiable identity signals
//! nothing, so a pid reused after the shell exited long ago
//! is never signalled by mistake.

use std::time::Duration;

mod manager;
mod process;
mod session;
mod shell;
mod stream;
#[cfg(test)]
mod tests;
mod types;

#[allow(unused_imports)]
pub use manager::TerminalManager;
#[allow(unused_imports)]
pub use shell::{clamp_size, default_shell, resolve_cwd, resolve_shell, shell_label, ShellSpec};
#[allow(unused_imports)]
pub use types::{
    EventSink, ExitInfo, SessionInfo, SpawnRequest, TerminalEvent, INPUT_QUEUE_CHUNKS, MAX_COLS,
    MAX_INPUT_BYTES, MAX_ROWS, MAX_SESSIONS, MAX_SHELL_ARGS, MAX_SHELL_TEXT_BYTES, MIN_COLS,
    MIN_ROWS, OUTPUT_CHUNK_BYTES, OUTPUT_QUEUE_BYTES, OUTPUT_WINDOW_CHUNKS,
};

/// How long exit delivery waits, after the process ends, for
/// output that was already buffered to be read and
/// acknowledged before reporting the exit. Output arriving
/// later (a grandchild still writing) is still delivered,
/// after the exit.
const EXIT_GRACE: Duration = Duration::from_millis(500);
/// Quiet period required before the exit is reported while a
/// grandchild holds the pseudo-terminal open.
const EXIT_IDLE: Duration = Duration::from_millis(100);
/// Longest exit delivery waits, whether on a grandchild that
/// keeps writing or on a consumer that has not acknowledged
/// buffered output; the exit is then reported and later
/// output still follows it.
const EXIT_MAX_WAIT: Duration = Duration::from_secs(2);
/// Grace between `SIGHUP` and `SIGKILL` for a process group.
#[cfg(unix)]
const TERMINATE_GRACE: Duration = Duration::from_millis(300);
