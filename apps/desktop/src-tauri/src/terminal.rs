//! Integrated terminal sessions over a pseudo-terminal.
//!
//! `portable-pty` owns the platform pseudo-terminal (Unix PTY,
//! Windows `ConPTY`); this module owns the session registry, shell
//! and working-directory resolution, size and input bounds, and
//! output delivery. Output crosses a bounded channel, so a
//! program that produces output faster than the interface
//! consumes it blocks on the pseudo-terminal instead of growing
//! an unbounded queue in this process.
//!
//! The shell is explicit: a configured program and arguments run
//! exactly as configured, with no implicit flags. Without a
//! configuration the default is the user's shell from `SHELL` on
//! Unix (falling back to `/bin/sh`) and PowerShell on Windows
//! (falling back to `COMSPEC`, then `cmd.exe`).

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;

/// Smallest terminal width the interface may request.
pub const MIN_COLS: u16 = 2;
/// Largest terminal width; wider requests clamp to this.
pub const MAX_COLS: u16 = 1_000;
/// Smallest terminal height the interface may request.
pub const MIN_ROWS: u16 = 1;
/// Largest terminal height; taller requests clamp to this.
pub const MAX_ROWS: u16 = 500;
/// Most sessions kept at once, exited ones included. An exited
/// session stays listed until it is closed, so its exit state
/// remains visible exactly once.
pub const MAX_SESSIONS: usize = 16;
/// Largest single output chunk delivered to the interface.
pub const OUTPUT_CHUNK_BYTES: usize = 16 * 1024;
/// Output chunks buffered between the reader and delivery. At
/// most `OUTPUT_QUEUE_CHUNKS * OUTPUT_CHUNK_BYTES` bytes wait in
/// this process; beyond that the producing program blocks.
pub const OUTPUT_QUEUE_CHUNKS: usize = 64;
/// Largest single input write. The interface chunks larger
/// pastes; a larger write is refused rather than truncated.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// Most configured shell arguments accepted.
pub const MAX_SHELL_ARGS: usize = 32;
/// Longest configured shell program or argument accepted.
pub const MAX_SHELL_TEXT_BYTES: usize = 4_096;
/// How long exit delivery waits for buffered output to drain
/// before reporting the exit anyway. A background grandchild
/// holding the pseudo-terminal open must not hide the exit.
const EXIT_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Clamps a requested terminal size into the supported range.
/// Zero and oversized requests clamp instead of failing, so a
/// panel measured mid-layout never breaks the session.
#[must_use]
pub fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (
        cols.clamp(MIN_COLS, MAX_COLS),
        rows.clamp(MIN_ROWS, MAX_ROWS),
    )
}

/// Splits `data` into chunks of at most `max` bytes. A `max` of
/// zero yields no chunks rather than looping forever.
#[must_use]
pub fn split_chunks(data: &[u8], max: usize) -> Vec<&[u8]> {
    if max == 0 {
        return Vec::new();
    }
    data.chunks(max).collect()
}

/// A resolved shell program, its arguments, and the short label
/// shown on the terminal tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSpec {
    pub program: String,
    pub args: Vec<String>,
    pub label: String,
}

/// Short tab label for a shell program: its file name without a
/// trailing `.exe`, so `/bin/zsh` and `powershell.exe` read as
/// `zsh` and `powershell`.
#[must_use]
pub fn shell_label(program: &str) -> String {
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(program);
    let label = name.strip_suffix(".exe").unwrap_or(name);
    if label.is_empty() {
        "Terminal".to_owned()
    } else {
        label.to_owned()
    }
}

fn validate_shell_text(what: &str, text: &str) -> Result<(), String> {
    if text.len() > MAX_SHELL_TEXT_BYTES {
        return Err(format!("terminal {what} is too long"));
    }
    if text.contains('\0') {
        return Err(format!("terminal {what} must not contain a null character"));
    }
    Ok(())
}

/// The default shell for a platform, from environment values.
/// `on_path` reports whether a bare program name resolves on
/// `PATH`; it is a parameter so the Windows order is testable on
/// any platform.
#[must_use]
pub fn default_shell(
    windows: bool,
    shell_env: Option<&str>,
    comspec_env: Option<&str>,
    on_path: impl Fn(&str) -> bool,
) -> ShellSpec {
    let program = if windows {
        if on_path("pwsh.exe") {
            "pwsh.exe".to_owned()
        } else if on_path("powershell.exe") {
            "powershell.exe".to_owned()
        } else if let Some(comspec) = comspec_env.filter(|value| !value.trim().is_empty()) {
            comspec.trim().to_owned()
        } else {
            "cmd.exe".to_owned()
        }
    } else if let Some(shell) = shell_env.filter(|value| !value.trim().is_empty()) {
        shell.trim().to_owned()
    } else {
        "/bin/sh".to_owned()
    };
    let label = shell_label(&program);
    ShellSpec {
        program,
        args: Vec::new(),
        label,
    }
}

fn on_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
}

/// Resolves the shell to run. A configured program (the
/// `terminal.shell` setting) runs with exactly the configured
/// arguments; an empty or absent program selects the platform
/// default and the configured arguments still apply, so
/// `terminal.args` alone can request a login shell.
pub fn resolve_shell(
    configured_program: Option<&str>,
    configured_args: &[String],
) -> Result<ShellSpec, String> {
    if configured_args.len() > MAX_SHELL_ARGS {
        return Err(format!(
            "terminal shell takes at most {MAX_SHELL_ARGS} arguments"
        ));
    }
    for arg in configured_args {
        validate_shell_text("shell argument", arg)?;
    }
    let configured = configured_program
        .map(str::trim)
        .filter(|program| !program.is_empty());
    let mut spec = match configured {
        Some(program) => {
            validate_shell_text("shell", program)?;
            ShellSpec {
                program: program.to_owned(),
                args: Vec::new(),
                label: shell_label(program),
            }
        }
        None => default_shell(
            cfg!(windows),
            std::env::var("SHELL").ok().as_deref(),
            std::env::var("COMSPEC").ok().as_deref(),
            on_path,
        ),
    };
    spec.args = configured_args.to_vec();
    Ok(spec)
}

/// Resolves the working directory for a new session. An explicit
/// directory must exist; without one the session starts in the
/// home directory, or the process directory when there is no
/// usable home.
pub fn resolve_cwd(
    requested: Option<&str>,
    home: Option<PathBuf>,
    current: PathBuf,
) -> Result<PathBuf, String> {
    if let Some(requested) = requested.map(str::trim).filter(|path| !path.is_empty()) {
        let path = PathBuf::from(requested);
        if !path.is_dir() {
            return Err(format!("terminal folder does not exist: {requested}"));
        }
        return Ok(path);
    }
    if let Some(home) = home.filter(|path| path.is_dir()) {
        return Ok(home);
    }
    Ok(current)
}

fn home_directory() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// What the interface asked for when starting a session. Every
/// field is explicit; `None` selects the documented default.
#[derive(Debug, Clone, Default)]
pub struct SpawnRequest {
    pub shell: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

/// A session as the interface lists it.
#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub id: u64,
    pub label: String,
    pub cwd: String,
}

/// One asynchronous session event, delivered in output order.
/// `Exit` follows the output that was buffered when the process
/// ended; output arriving after `Exit` (a grandchild still
/// writing) is still delivered and must still be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Output { id: u64, data: Vec<u8> },
    Exit { id: u64, code: Option<u32> },
}

/// Receives session events on delivery threads.
pub type EventSink = Arc<dyn Fn(TerminalEvent) + Send + Sync>;

/// Whether a session process is still running. The exit code
/// is `None` when the process died by signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitState {
    Running,
    Exited(Option<u32>),
}

struct Session {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    exit_state: ExitState,
}

#[derive(Default)]
struct Registry {
    sessions: BTreeMap<u64, Session>,
    next_id: u64,
}

/// Every live and exited-but-unclosed terminal session. Ids are
/// stable and never reused, so a late event for a closed session
/// can never land in a newer one.
#[derive(Default)]
pub struct TerminalManager {
    registry: Arc<Mutex<Registry>>,
}

/// Streams one session's output to `sink` and reports its exit.
///
/// Reader -> bounded channel -> delivery. The reader blocks when
/// the channel is full, which fills the pseudo-terminal buffer
/// and blocks the producing program: backpressure instead of an
/// unbounded queue.
fn stream_session(
    id: u64,
    reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    registry: Arc<Mutex<Registry>>,
    sink: EventSink,
) {
    // Reader -> bounded channel -> delivery. The reader blocks
    // when the channel is full, which fills the pseudo-terminal
    // buffer and blocks the producing program: backpressure
    // instead of an unbounded queue.
    let (chunk_sender, chunk_receiver): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) =
        sync_channel(OUTPUT_QUEUE_CHUNKS);
    let (drained_sender, drained_receiver) = sync_channel::<()>(1);

    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buffer = vec![0_u8; OUTPUT_CHUNK_BYTES];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    for chunk in split_chunks(&buffer[..count], OUTPUT_CHUNK_BYTES) {
                        if chunk_sender.send(chunk.to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        }
    });

    let output_sink = Arc::clone(&sink);
    std::thread::spawn(move || {
        while let Ok(data) = chunk_receiver.recv() {
            output_sink(TerminalEvent::Output { id, data });
        }
        let _ = drained_sender.send(());
    });

    std::thread::spawn(move || {
        let code = child.wait().ok().and_then(|status| {
            if status.signal().is_some() {
                None
            } else {
                Some(status.exit_code())
            }
        });
        // Let buffered output land before the exit is reported,
        // but never wait long on a grandchild holding the
        // pseudo-terminal open.
        let _ = drained_receiver.recv_timeout(EXIT_DRAIN_TIMEOUT);
        if let Ok(mut registry) = registry.lock() {
            if let Some(session) = registry.sessions.get_mut(&id) {
                session.exit_state = ExitState::Exited(code);
            }
        }
        sink(TerminalEvent::Exit { id, code });
    });
}

impl TerminalManager {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.registry
            .lock()
            .map_err(|_| "terminal state is unavailable".to_owned())
    }

    /// Starts a session and streams its output to `sink`.
    pub fn spawn(&self, request: &SpawnRequest, sink: EventSink) -> Result<SessionInfo, String> {
        let spec = resolve_shell(request.shell.as_deref(), &request.args)?;
        let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let cwd = resolve_cwd(request.cwd.as_deref(), home_directory(), current)?;
        let (cols, rows) = clamp_size(request.cols, request.rows);

        {
            let registry = self.lock()?;
            if registry.sessions.len() >= MAX_SESSIONS {
                return Err(format!(
                    "at most {MAX_SESSIONS} terminals can be open; close one first"
                ));
            }
        }

        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| "could not create a terminal".to_owned())?;

        let mut command = CommandBuilder::new(&spec.program);
        command.args(&spec.args);
        command.cwd(&cwd);
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| format!("could not start shell {}: {error}", spec.program))?;
        // The slave end belongs to the child; keeping it open here
        // would delay end-of-file on the master forever.
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|_| "could not read from the terminal".to_owned())?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|_| "could not write to the terminal".to_owned())?;
        let killer = child.clone_killer();

        let info = {
            let mut registry = self.lock()?;
            registry.next_id += 1;
            let id = registry.next_id;
            let info = SessionInfo {
                id,
                label: spec.label.clone(),
                cwd: cwd.display().to_string(),
            };
            registry.sessions.insert(
                id,
                Session {
                    master: pair.master,
                    writer,
                    killer,
                    exit_state: ExitState::Running,
                },
            );
            info
        };
        stream_session(info.id, reader, child, Arc::clone(&self.registry), sink);
        Ok(info)
    }

    /// Writes input to a running session. Writing to an exited
    /// or unknown session is an error, never a silent drop.
    pub fn write(&self, id: u64, data: &str) -> Result<(), String> {
        if data.len() > MAX_INPUT_BYTES {
            return Err("terminal input is too large".to_owned());
        }
        let mut registry = self.lock()?;
        let session = registry
            .sessions
            .get_mut(&id)
            .ok_or_else(|| "terminal session is not open".to_owned())?;
        if matches!(session.exit_state, ExitState::Exited(_)) {
            return Err("terminal has exited".to_owned());
        }
        let result = session
            .writer
            .write_all(data.as_bytes())
            .and_then(|()| session.writer.flush())
            .map_err(|_| "could not write to the terminal".to_owned());
        drop(registry);
        result
    }

    /// Resizes a session, clamping the requested size. Resizing
    /// an exited session is a no-op so panel layout after exit
    /// never errors; an unknown session is an error.
    pub fn resize(&self, id: u64, cols: u16, rows: u16) -> Result<(), String> {
        let (cols, rows) = clamp_size(cols, rows);
        let registry = self.lock()?;
        let session = registry
            .sessions
            .get(&id)
            .ok_or_else(|| "terminal session is not open".to_owned())?;
        if matches!(session.exit_state, ExitState::Exited(_)) {
            return Ok(());
        }
        let result = session
            .master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| "could not resize the terminal".to_owned());
        drop(registry);
        result
    }

    /// Closes a session, killing its process when still running.
    /// Closing an unknown session, including closing twice, is
    /// an error.
    pub fn close(&self, id: u64) -> Result<(), String> {
        let session = {
            let mut registry = self.lock()?;
            registry
                .sessions
                .remove(&id)
                .ok_or_else(|| "terminal session is not open".to_owned())?
        };
        let mut session = session;
        if matches!(session.exit_state, ExitState::Running) {
            let _ = session.killer.kill();
        }
        // Dropping the master and writer closes the
        // pseudo-terminal; the reader then ends and the waiter
        // reports an exit the interface ignores for a closed id.
        drop(session);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc::channel;

    fn collect_sink() -> (EventSink, Receiver<TerminalEvent>) {
        let (sender, receiver) = channel();
        let sink: EventSink = Arc::new(move |event| {
            let _ = sender.send(event);
        });
        (sink, receiver)
    }

    fn wait_for_exit(receiver: &Receiver<TerminalEvent>, id: u64) -> (String, Option<u32>) {
        let mut output = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for exit");
            match receiver.recv_timeout(remaining) {
                Ok(TerminalEvent::Output { id: event_id, data }) if event_id == id => {
                    output.extend_from_slice(&data);
                }
                Ok(TerminalEvent::Exit { id: event_id, code }) if event_id == id => {
                    return (String::from_utf8_lossy(&output).into_owned(), code);
                }
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
    }

    fn sh_request(cwd: &Path) -> SpawnRequest {
        SpawnRequest {
            shell: Some("/bin/sh".to_owned()),
            args: Vec::new(),
            cwd: Some(cwd.display().to_string()),
            cols: 80,
            rows: 24,
        }
    }

    #[test]
    fn size_clamps_zero_and_huge_requests() {
        assert_eq!(clamp_size(0, 0), (MIN_COLS, MIN_ROWS));
        assert_eq!(clamp_size(u16::MAX, u16::MAX), (MAX_COLS, MAX_ROWS));
        assert_eq!(clamp_size(80, 24), (80, 24));
    }

    #[test]
    fn chunks_are_bounded_and_lossless() {
        let data = vec![b'x'; OUTPUT_CHUNK_BYTES * 3 + 5];
        let chunks = split_chunks(&data, OUTPUT_CHUNK_BYTES);
        assert_eq!(chunks.len(), 4);
        assert!(chunks.iter().all(|chunk| chunk.len() <= OUTPUT_CHUNK_BYTES));
        assert_eq!(chunks.concat(), data);
        assert_eq!(split_chunks(&data, 0).len(), 0);
        assert_eq!(split_chunks(&[], 16).len(), 0);
    }

    #[test]
    fn shell_label_strips_directories_and_exe() {
        assert_eq!(shell_label("/bin/zsh"), "zsh");
        assert_eq!(shell_label("C:\\Windows\\powershell.exe"), "powershell");
        assert_eq!(shell_label("fish"), "fish");
        assert_eq!(shell_label(""), "Terminal");
    }

    #[test]
    fn default_shell_follows_platform_order() {
        let unix = default_shell(false, Some("/usr/bin/fish"), None, |_| false);
        assert_eq!(unix.program, "/usr/bin/fish");
        let unix_fallback = default_shell(false, Some("  "), None, |_| false);
        assert_eq!(unix_fallback.program, "/bin/sh");
        let windows = default_shell(true, None, Some("C:\\cmd.exe"), |name| {
            name == "powershell.exe"
        });
        assert_eq!(windows.program, "powershell.exe");
        let windows_comspec = default_shell(true, None, Some("C:\\cmd.exe"), |_| false);
        assert_eq!(windows_comspec.program, "C:\\cmd.exe");
        let windows_fallback = default_shell(true, None, None, |_| false);
        assert_eq!(windows_fallback.program, "cmd.exe");
    }

    #[test]
    fn configured_shell_and_args_are_exact_and_validated() {
        let spec = resolve_shell(Some(" /bin/bash "), &["-l".to_owned()]).unwrap();
        assert_eq!(spec.program, "/bin/bash");
        assert_eq!(spec.args, vec!["-l".to_owned()]);
        assert!(resolve_shell(Some("/bin/sh\0"), &[]).is_err());
        let many = vec!["x".to_owned(); MAX_SHELL_ARGS + 1];
        assert!(resolve_shell(Some("/bin/sh"), &many).is_err());
        let long = vec!["x".repeat(MAX_SHELL_TEXT_BYTES + 1)];
        assert!(resolve_shell(Some("/bin/sh"), &long).is_err());
    }

    #[test]
    fn cwd_must_exist_when_explicit() {
        let missing = PathBuf::from("/palim-no-such-folder-xyz");
        assert!(resolve_cwd(Some("/palim-no-such-folder-xyz"), None, PathBuf::from(".")).is_err());
        assert!(!missing.is_dir());
        let home = std::env::temp_dir();
        assert_eq!(
            resolve_cwd(None, Some(home.clone()), PathBuf::from(".")).unwrap(),
            home
        );
        assert_eq!(
            resolve_cwd(Some("  "), None, PathBuf::from("/tmp")).unwrap(),
            PathBuf::from("/tmp")
        );
    }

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
        let (output, code) = wait_for_exit(&receiver, info.id);
        assert!(output.contains("palim-terminal-ok"), "output: {output}");
        assert_eq!(code, Some(3));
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
        let directory =
            std::env::temp_dir().join(format!("palim-terminal-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let manager = TerminalManager::default();
        let (sink, receiver) = collect_sink();
        let info = manager.spawn(&sh_request(&directory), sink).unwrap();
        manager.write(info.id, "pwd\n").unwrap();
        manager.write(info.id, "exit\n").unwrap();
        let (output, code) = wait_for_exit(&receiver, info.id);
        assert_eq!(code, Some(0));
        let expected = directory.canonicalize().unwrap().display().to_string();
        assert!(output.contains(&expected), "output: {output}");
        manager.close(info.id).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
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
        let (_output, _code) = wait_for_exit(&receiver, info.id);
    }

    #[cfg(unix)]
    #[test]
    fn huge_output_burst_arrives_in_bounded_chunks() {
        let manager = TerminalManager::default();
        let (sink, receiver) = collect_sink();
        let info = manager
            .spawn(&sh_request(&std::env::temp_dir()), sink)
            .unwrap();
        // About 2 MiB of output: many chunks, each bounded, and
        // the bounded queue applies backpressure rather than
        // buffering it all in this process.
        manager
            .write(
                info.id,
                "head -c 2097152 /dev/zero | tr '\\0' 'y'; printf '\\nburst-done\\n'\n",
            )
            .unwrap();
        manager.write(info.id, "exit\n").unwrap();
        let mut total = 0_usize;
        let mut chunks = 0_usize;
        let mut saw_done = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out in burst");
            match receiver.recv_timeout(remaining) {
                Ok(TerminalEvent::Output { id, data }) if id == info.id => {
                    assert!(data.len() <= OUTPUT_CHUNK_BYTES);
                    total += data.len();
                    chunks += 1;
                    if String::from_utf8_lossy(&data).contains("burst-done") {
                        saw_done = true;
                    }
                }
                Ok(TerminalEvent::Exit { id, .. }) if id == info.id => break,
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        assert!(saw_done);
        assert!(total >= 2_097_152, "total: {total}");
        assert!(chunks > 10, "chunks: {chunks}");
        manager.close(info.id).unwrap();
    }

    #[cfg(unix)]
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
}
