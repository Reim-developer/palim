//! Integrated terminal sessions over a pseudo-terminal.
//!
//! `portable-pty` owns the platform pseudo-terminal (Unix PTY,
//! Windows `ConPTY`); this module owns the session registry, shell
//! and working-directory resolution, size and input bounds, and
//! output delivery. Input crosses a bounded writer queue and
//! output crosses a bounded channel plus an acknowledgement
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
//! Closing a session terminates its whole process group on
//! Unix (`SIGHUP`, then `SIGKILL` after a grace period) and its
//! job object on Windows, so grandchildren do not outlive the
//! tab. The same cleanup runs when the application exits.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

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
/// Output chunks buffered between the reader and delivery.
pub const OUTPUT_QUEUE_CHUNKS: usize = 64;
/// Output chunks sent to the interface before it must
/// acknowledge processed chunks. At most this many chunks wait
/// in the emulator queue, far below any queue limit there.
pub const OUTPUT_WINDOW_CHUNKS: u64 = 8;
/// Input chunks buffered for the writer thread. A write that
/// finds the queue full is refused with a plain error; the
/// interface retries while the session is alive, so a paste to
/// a program that is not reading never blocks the interface.
pub const INPUT_QUEUE_CHUNKS: usize = 16;
/// Largest single input write. The interface chunks larger
/// pastes; a larger write is refused rather than truncated.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// Most configured shell arguments accepted.
pub const MAX_SHELL_ARGS: usize = 32;
/// Longest configured shell program or argument accepted.
pub const MAX_SHELL_TEXT_BYTES: usize = 4_096;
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
    /* An environment value that no longer names an existing
     * program is stale, not a configuration: fall back instead
     * of failing every terminal until the environment is fixed.
     * A configured shell is explicit and never falls back. */
    let existing = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|program| !program.is_empty() && on_path(program))
            .map(str::to_owned)
    };
    let program = if windows {
        if on_path("pwsh.exe") {
            "pwsh.exe".to_owned()
        } else if on_path("powershell.exe") {
            "powershell.exe".to_owned()
        } else if let Some(comspec) = existing(comspec_env) {
            comspec
        } else {
            "cmd.exe".to_owned()
        }
    } else if let Some(shell) = existing(shell_env) {
        shell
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
    let candidate = PathBuf::from(program);
    if candidate.is_absolute() || program.contains('/') || program.contains('\\') {
        return candidate.is_file();
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
}

/// Resolves the shell to run. A configured program (the
/// `terminal.shell` setting) runs exactly as written, with
/// exactly the configured arguments; surrounding whitespace is
/// an error, never trimmed away. An empty or absent program
/// selects the platform default and the configured arguments
/// still apply, so `terminal.args` alone can request a login
/// shell.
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
    let configured = configured_program.filter(|program| !program.is_empty());
    let mut spec = match configured {
        Some(program) => {
            validate_shell_text("shell", program)?;
            if program.trim() != program {
                return Err(
                    "terminal shell must not have leading or trailing whitespace".to_owned(),
                );
            }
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
    if let Some(requested) = requested.filter(|path| !path.is_empty()) {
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

/// How a session process ended. `code` is `None` and `signal`
/// names the signal when the process died by signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<u32>,
    pub signal: Option<String>,
}

/// One asynchronous session event. Output chunks carry a
/// sequence number starting at 1; the interface acknowledges a
/// chunk with [`TerminalManager::acknowledge`] after the
/// emulator has processed it, and at most
/// [`OUTPUT_WINDOW_CHUNKS`] unacknowledged chunks are sent.
/// `Exit` follows the output that was buffered when the process
/// ended; output arriving after `Exit` (a grandchild still
/// writing) is still delivered and must still be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    Output { id: u64, seq: u64, data: Vec<u8> },
    Exit { id: u64, exit: ExitInfo },
}

/// Receives session events on delivery threads.
pub type EventSink = Arc<dyn Fn(TerminalEvent) + Send + Sync>;

/// Wakes the delivery thread when anything it waits on
/// changes: a chunk, the exit, an acknowledgement, or
/// cancellation. The generation counter makes a wakeup
/// impossible to miss between checking state and waiting, so
/// delivery blocks on a condition variable instead of
/// polling.
struct Wake {
    generation: Mutex<u64>,
    condvar: Condvar,
}

impl Wake {
    const fn new() -> Self {
        Self {
            generation: Mutex::new(0),
            condvar: Condvar::new(),
        }
    }

    fn notify(&self) {
        if let Ok(mut generation) = self.generation.lock() {
            *generation = generation.wrapping_add(1);
        }
        self.condvar.notify_all();
    }

    fn generation(&self) -> u64 {
        self.generation.lock().map_or(0, |generation| *generation)
    }

    /// Waits until the generation moves past `seen` or
    /// `timeout` passes, whichever comes first.
    fn wait_since(&self, seen: u64, timeout: Duration) {
        let Ok(generation) = self.generation.lock() else {
            std::thread::sleep(timeout);
            return;
        };
        if *generation != seen {
            return;
        }
        let _ = self.condvar.wait_timeout(generation, timeout);
    }
}

/// State shared between the registry and a session's threads.
/// Acknowledgements and cancellation are atomics so neither
/// side ever waits on the registry lock.
struct SessionShared {
    acknowledged_seq: AtomicU64,
    /// Highest sequence delivery has sent. Acknowledgements
    /// clamp to it, so acknowledging output that was never
    /// sent cannot open the window for future output.
    sent_seq: AtomicU64,
    cancelled: AtomicBool,
    exit: Mutex<Option<ExitInfo>>,
    wake: Wake,
}

impl SessionShared {
    const fn new() -> Self {
        Self {
            acknowledged_seq: AtomicU64::new(0),
            sent_seq: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            exit: Mutex::new(None),
            wake: Wake::new(),
        }
    }

    fn exited(&self) -> bool {
        self.exit.lock().is_ok_and(|exit| exit.is_some())
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.wake.notify();
    }
}

/// A Windows job object holding the session process tree.
/// `KILL_ON_JOB_CLOSE` also covers application exit: when this
/// process dies, the operating system closes the handle and
/// terminates every process in the job.
#[cfg(windows)]
struct JobHandle(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a job handle may be used from any thread; the wrapper
// owns it exclusively and closes it exactly once on drop.
#[cfg(windows)]
unsafe impl Send for JobHandle {}
#[cfg(windows)]
unsafe impl Sync for JobHandle {}

#[cfg(windows)]
impl JobHandle {
    fn assign(process: std::os::windows::io::RawHandle) -> Option<Self> {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
            SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        };
        // SAFETY: every handle is checked before use, the limit
        // structure is fully initialized, and a failed step
        // closes the job handle before returning.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let length = u32::try_from(std::mem::size_of_val(&limits)).ok()?;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(limits).cast(),
                length,
            ) == 0
            {
                CloseHandle(job);
                return None;
            }
            if AssignProcessToJobObject(job, process.cast()) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self(job))
        }
    }

    fn terminate(&self) {
        // SAFETY: the handle is owned by this wrapper and stays
        // open for the duration of the call.
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0, 1);
        }
    }
}

#[cfg(windows)]
impl Drop for JobHandle {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this wrapper and is
        // closed exactly once, here.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

struct Session {
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    input: SyncSender<Vec<u8>>,
    shared: Arc<SessionShared>,
    #[cfg(unix)]
    pid: Option<u32>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    #[cfg(windows)]
    job: Option<JobHandle>,
}

#[derive(Default)]
struct Registry {
    sessions: BTreeMap<u64, Session>,
    /// Slots reserved by spawns in progress. The cap counts
    /// sessions plus reservations, so concurrent spawns cannot
    /// race past it.
    reservations: usize,
    next_id: u64,
}

/// Releases a spawn reservation unless it was converted into a
/// session, so every failure path frees the slot.
struct ReservationGuard {
    registry: Arc<Mutex<Registry>>,
    armed: bool,
}

impl ReservationGuard {
    const fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ReservationGuard {
    fn drop(&mut self) {
        if self.armed {
            if let Ok(mut registry) = self.registry.lock() {
                registry.reservations = registry.reservations.saturating_sub(1);
            }
        }
    }
}

/// Every live and exited-but-unclosed terminal session. Ids are
/// stable and never reused, so a late event for a closed session
/// can never land in a newer one.
#[derive(Default)]
pub struct TerminalManager {
    registry: Arc<Mutex<Registry>>,
}

enum ReaderEvent {
    Chunk(Vec<u8>),
    End,
}

/// Streams one session's output to `sink` and reports its exit.
///
/// Reader -> bounded channel -> delivery -> interface, with an
/// acknowledgement window on the last hop. The reader blocks
/// when the channel is full and delivery blocks when the window
/// is unacknowledged; both fill the pseudo-terminal buffer and
/// block the producing program: backpressure instead of an
/// unbounded queue in either process. The exit is reported
/// only after buffered output has been delivered and
/// acknowledged, but never longer than `EXIT_MAX_WAIT` even
/// when the consumer is slow; output a grandchild writes
/// afterwards is still delivered, after the exit. Delivery
/// blocks on a condition variable between events.
fn stream_session(
    id: u64,
    reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    shared: Arc<SessionShared>,
    sink: EventSink,
) {
    let (chunk_sender, chunk_receiver): (SyncSender<ReaderEvent>, Receiver<ReaderEvent>) =
        sync_channel(OUTPUT_QUEUE_CHUNKS);
    let (exit_sender, exit_receiver) = channel::<ExitInfo>();

    let reader_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buffer = vec![0_u8; OUTPUT_CHUNK_BYTES];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if chunk_sender
                        .send(ReaderEvent::Chunk(buffer[..count].to_vec()))
                        .is_err()
                    {
                        reader_shared.wake.notify();
                        return;
                    }
                    reader_shared.wake.notify();
                }
            }
        }
        let _ = chunk_sender.send(ReaderEvent::End);
        reader_shared.wake.notify();
    });

    let waiter_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        let exit = child.wait().map_or(
            ExitInfo {
                code: None,
                signal: None,
            },
            |status| {
                status.signal().map_or_else(
                    || ExitInfo {
                        code: Some(status.exit_code()),
                        signal: None,
                    },
                    |signal| ExitInfo {
                        code: None,
                        signal: Some(signal.to_owned()),
                    },
                )
            },
        );
        if let Ok(mut slot) = waiter_shared.exit.lock() {
            *slot = Some(exit.clone());
        }
        let _ = exit_sender.send(exit);
        waiter_shared.wake.notify();
    });

    std::thread::spawn(move || {
        deliver_session(id, &chunk_receiver, &exit_receiver, &shared, &sink);
    });
}

/// Delivery half of [`stream_session`]: sends output within
/// the acknowledgement window and reports the exit after
/// buffered output, bounded by `EXIT_MAX_WAIT`, as documented
/// there.
fn deliver_session(
    id: u64,
    chunk_receiver: &Receiver<ReaderEvent>,
    exit_receiver: &Receiver<ExitInfo>,
    shared: &Arc<SessionShared>,
    sink: &EventSink,
) {
    let mut pending: VecDeque<Vec<u8>> = VecDeque::new();
    let mut next_seq: u64 = 1;
    let mut sent_seq: u64 = 0;
    let mut reader_ended = false;
    let mut exit: Option<ExitInfo> = None;
    let mut exit_at: Option<Instant> = None;
    let mut exit_sent = false;
    let mut last_chunk_at = Instant::now();
    loop {
        if shared.cancelled.load(Ordering::Acquire) {
            return;
        }
        let seen = shared.wake.generation();
        let mut progressed = false;
        if exit.is_none() {
            match exit_receiver.try_recv() {
                Ok(info) => {
                    exit = Some(info);
                    exit_at = Some(Instant::now());
                    progressed = true;
                }
                Err(TryRecvError::Disconnected) => {
                    exit = Some(ExitInfo {
                        code: None,
                        signal: None,
                    });
                    exit_at = Some(Instant::now());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let acknowledged = shared
            .acknowledged_seq
            .load(Ordering::Acquire)
            .min(sent_seq);
        let unacknowledged = sent_seq - acknowledged;
        /* Pull from the reader only while the window has
         * room, so pending output here stays bounded by the
         * window and the rest waits in the bounded channel
         * and the pseudo-terminal buffer. */
        while !reader_ended && (pending.len() as u64) + unacknowledged < OUTPUT_WINDOW_CHUNKS {
            match chunk_receiver.try_recv() {
                Ok(ReaderEvent::Chunk(data)) => {
                    pending.push_back(data);
                    last_chunk_at = Instant::now();
                    progressed = true;
                }
                Ok(ReaderEvent::End) | Err(TryRecvError::Disconnected) => {
                    reader_ended = true;
                    progressed = true;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        let mut unacknowledged_now = unacknowledged;
        while unacknowledged_now < OUTPUT_WINDOW_CHUNKS {
            let Some(data) = pending.pop_front() else {
                break;
            };
            let seq = next_seq;
            next_seq += 1;
            sent_seq = seq;
            /* Publish before sending, so an acknowledgement
             * for this chunk never clamps below it. */
            shared.sent_seq.store(seq, Ordering::Release);
            unacknowledged_now += 1;
            progressed = true;
            sink(TerminalEvent::Output { id, seq, data });
        }
        let drained = pending.is_empty() && unacknowledged_now == 0;
        if !exit_sent {
            if let (Some(info), Some(since)) = (&exit, exit_at) {
                let now = Instant::now();
                let grace_done = now >= since + EXIT_GRACE && now >= last_chunk_at + EXIT_IDLE;
                /* The maximum wait bounds a slow consumer too:
                 * unacknowledged output delays the exit only
                 * this long, and the output still follows. */
                let waited_long_enough = now >= since + EXIT_MAX_WAIT;
                if (drained && (reader_ended || grace_done)) || waited_long_enough {
                    sink(TerminalEvent::Exit {
                        id,
                        exit: info.clone(),
                    });
                    exit_sent = true;
                    progressed = true;
                }
            }
        }
        if exit_sent && reader_ended && drained {
            return;
        }
        if !progressed {
            /* Block until a chunk, the exit, an
             * acknowledgement, or cancellation wakes delivery,
             * or the next exit deadline arrives. The cap is a
             * safety net, not the mechanism. */
            let mut wait = Duration::from_millis(250);
            if !exit_sent {
                if let Some(since) = exit_at {
                    let now = Instant::now();
                    let max_wait = (since + EXIT_MAX_WAIT).saturating_duration_since(now);
                    wait = wait.min(max_wait);
                    if drained {
                        let grace_at = (since + EXIT_GRACE).max(last_chunk_at + EXIT_IDLE);
                        wait = wait.min(grace_at.saturating_duration_since(now));
                    }
                }
            }
            shared.wake.wait_since(seen, wait);
        }
    }
}

/// Owns the pseudo-terminal writer on its own thread. Writes
/// may block while the program is not reading; that block
/// holds no lock and stalls only this session's input queue.
fn spawn_writer(mut writer: Box<dyn Write + Send>) -> SyncSender<Vec<u8>> {
    let (sender, receiver): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>) =
        sync_channel(INPUT_QUEUE_CHUNKS);
    std::thread::spawn(move || {
        while let Ok(data) = receiver.recv() {
            if writer
                .write_all(&data)
                .and_then(|()| writer.flush())
                .is_err()
            {
                return;
            }
        }
    });
    sender
}

#[cfg(unix)]
fn signal_process_group(pid: u32, signal: i32) {
    // The child is a session leader (portable-pty calls
    // setsid), so its process group id is its pid and a
    // negative pid signals that group. A group that no longer
    // exists is not an error.
    if let Ok(pid) = i32::try_from(pid) {
        // SAFETY: kill with a negative pid targets a process
        // group; an absent group only yields ESRCH.
        unsafe {
            libc::kill(-pid, signal);
        }
    }
}

#[cfg(unix)]
fn signal_pid(pid: i32, signal: i32) {
    // SAFETY: an absent process only yields ESRCH.
    unsafe {
        libc::kill(pid, signal);
    }
}

/// Every process in the session led by `leader`. Job control
/// puts each shell job in its own process group, so the
/// leader's group alone does not cover grandchildren; the
/// session does. Linux reads `/proc`; other Unix platforms
/// fall back to the leader, whose group is signalled too.
#[cfg(target_os = "linux")]
fn session_pids(leader: u32) -> Vec<i32> {
    let mut pids = Vec::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return pids;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(pid) = name.parse::<i32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        /* Fields after the parenthesized command name: state,
         * ppid, pgrp, session. The command name may contain
         * spaces and parentheses, so split after the last one. */
        let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
            continue;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields
            .get(3)
            .and_then(|session| session.parse::<u32>().ok())
            == Some(leader)
        {
            pids.push(pid);
        }
    }
    pids
}

#[cfg(all(unix, not(target_os = "linux")))]
fn session_pids(leader: u32) -> Vec<i32> {
    i32::try_from(leader).into_iter().collect()
}

/// Signals the leader's group and every process in its
/// session, grandchildren in their own job groups included.
#[cfg(unix)]
fn signal_session(leader: u32, signal: i32) {
    signal_process_group(leader, signal);
    for pid in session_pids(leader) {
        signal_pid(pid, signal);
    }
}

/// Terminates a removed session's process tree. The shell may
/// already have exited while a grandchild still runs in its
/// session or job; closing the tab ends the grandchild too.
fn terminate_session(session: &Session) {
    session.shared.cancel();
    #[cfg(windows)]
    if let Some(job) = &session.job {
        job.terminate();
    }
    #[cfg(unix)]
    if let Some(pid) = session.pid {
        signal_session(pid, libc::SIGHUP);
        std::thread::spawn(move || {
            std::thread::sleep(TERMINATE_GRACE);
            /* Rescan: processes started during the grace period
             * are in the same session and end too. */
            signal_session(pid, libc::SIGKILL);
        });
        return;
    }
    if let Ok(mut killer) = session.killer.lock() {
        let _ = killer.kill();
    }
}

impl TerminalManager {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.registry
            .lock()
            .map_err(|_| "terminal state is unavailable".to_owned())
    }

    /// Starts a session and streams its output to `sink`.
    pub fn spawn(&self, request: &SpawnRequest, sink: EventSink) -> Result<SessionInfo, String> {
        /* Reserve the slot before any work that can block or
         * fail, so concurrent spawns cannot race past the cap
         * and every failure path releases the reservation. */
        let mut reservation = {
            let mut registry = self.lock()?;
            if registry.sessions.len() + registry.reservations >= MAX_SESSIONS {
                return Err(format!(
                    "at most {MAX_SESSIONS} terminals can be open; close one first"
                ));
            }
            registry.reservations += 1;
            let guard = ReservationGuard {
                registry: Arc::clone(&self.registry),
                armed: true,
            };
            drop(registry);
            guard
        };

        let spec = resolve_shell(request.shell.as_deref(), &request.args)?;
        let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let cwd = resolve_cwd(request.cwd.as_deref(), home_directory(), current)?;
        let (cols, rows) = clamp_size(request.cols, request.rows);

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

        #[cfg(unix)]
        let pid = child.process_id();
        #[cfg(windows)]
        let job = child.as_raw_handle().and_then(JobHandle::assign);

        let setup = pair
            .master
            .try_clone_reader()
            .and_then(|reader| pair.master.take_writer().map(|writer| (reader, writer)));
        let Ok((reader, writer)) = setup else {
            let mut killer = child.clone_killer();
            let _ = killer.kill();
            return Err("could not open the terminal".to_owned());
        };
        let killer = child.clone_killer();
        let shared = Arc::new(SessionShared::new());
        let session = Session {
            master: Arc::new(Mutex::new(pair.master)),
            input: spawn_writer(writer),
            shared: Arc::clone(&shared),
            #[cfg(unix)]
            pid,
            killer: Mutex::new(killer),
            #[cfg(windows)]
            job,
        };

        let info = {
            let mut registry = self.lock()?;
            /* Recheck under the lock: the reservation makes this
             * unreachable, and the session is refused rather
             * than exceeding the cap if it ever happens. */
            if registry.sessions.len() >= MAX_SESSIONS {
                drop(registry);
                terminate_session(&session);
                return Err(format!(
                    "at most {MAX_SESSIONS} terminals can be open; close one first"
                ));
            }
            registry.reservations = registry.reservations.saturating_sub(1);
            reservation.disarm();
            registry.next_id += 1;
            let id = registry.next_id;
            let info = SessionInfo {
                id,
                label: spec.label.clone(),
                cwd: cwd.display().to_string(),
            };
            registry.sessions.insert(id, session);
            info
        };
        stream_session(info.id, reader, child, shared, sink);
        Ok(info)
    }

    /// Queues input for a running session. The write itself
    /// happens on the session's writer thread; this call never
    /// blocks on the pseudo-terminal and never holds the
    /// registry lock across input. A full queue is a plain
    /// error the caller may retry. Writing to an exited or
    /// unknown session is an error, never a silent drop.
    pub fn write(&self, id: u64, data: &str) -> Result<(), String> {
        if data.len() > MAX_INPUT_BYTES {
            return Err("terminal input is too large".to_owned());
        }
        let (input, shared) = {
            let registry = self.lock()?;
            let session = registry
                .sessions
                .get(&id)
                .ok_or_else(|| "terminal session is not open".to_owned())?;
            let handles = (session.input.clone(), Arc::clone(&session.shared));
            drop(registry);
            handles
        };
        if shared.exited() {
            return Err("terminal has exited".to_owned());
        }
        match input.try_send(data.as_bytes().to_vec()) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err("terminal input queue is full".to_owned()),
            Err(TrySendError::Disconnected(_)) => Err("could not write to the terminal".to_owned()),
        }
    }

    /// Resizes a session, clamping the requested size. Resizing
    /// an exited session is a no-op so panel layout after exit
    /// never errors; an unknown session is an error. The
    /// registry lock is released before the resize.
    pub fn resize(&self, id: u64, cols: u16, rows: u16) -> Result<(), String> {
        let (cols, rows) = clamp_size(cols, rows);
        let (master, shared) = {
            let registry = self.lock()?;
            let session = registry
                .sessions
                .get(&id)
                .ok_or_else(|| "terminal session is not open".to_owned())?;
            let handles = (Arc::clone(&session.master), Arc::clone(&session.shared));
            drop(registry);
            handles
        };
        if shared.exited() {
            return Ok(());
        }
        let master = master
            .lock()
            .map_err(|_| "terminal state is unavailable".to_owned())?;
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|_| "could not resize the terminal".to_owned())
    }

    /// Acknowledges output chunks up to `seq` as processed by
    /// the interface, opening the delivery window. The
    /// acknowledgement clamps to the highest sequence actually
    /// sent, so acknowledging future output cannot open the
    /// window in advance. An acknowledgement for a closed
    /// session is a no-op: it races legitimately with closing
    /// the tab.
    pub fn acknowledge(&self, id: u64, seq: u64) {
        if let Ok(registry) = self.registry.lock() {
            if let Some(session) = registry.sessions.get(&id) {
                let sent = session.shared.sent_seq.load(Ordering::Acquire);
                session
                    .shared
                    .acknowledged_seq
                    .fetch_max(seq.min(sent), Ordering::AcqRel);
                session.shared.wake.notify();
            }
        }
    }

    /// Closes a session, terminating its process group or job
    /// when anything still runs in it. Closing an unknown
    /// session, including closing twice, is an error.
    pub fn close(&self, id: u64) -> Result<(), String> {
        let session = {
            let mut registry = self.lock()?;
            registry
                .sessions
                .remove(&id)
                .ok_or_else(|| "terminal session is not open".to_owned())?
        };
        terminate_session(&session);
        // Dropping the master and the input sender closes the
        // pseudo-terminal; the reader then ends and delivery
        // stops at the cancellation flag.
        drop(session);
        Ok(())
    }

    /// Closes every session. Used when the application exits so
    /// no shell or grandchild outlives it.
    pub fn close_all(&self) {
        let sessions: Vec<Session> = self.registry.lock().map_or_else(
            |_| Vec::new(),
            |mut registry| {
                std::mem::take(&mut registry.sessions)
                    .into_values()
                    .collect()
            },
        );
        for session in &sessions {
            terminate_session(session);
        }
        drop(sessions);
    }

    /// Closes every session and waits briefly for process
    /// groups that ignore `SIGHUP`, for application exit where
    /// detached escalation threads would die with the process.
    pub fn close_all_for_exit(&self) {
        let sessions: Vec<Session> = self.registry.lock().map_or_else(
            |_| Vec::new(),
            |mut registry| {
                std::mem::take(&mut registry.sessions)
                    .into_values()
                    .collect()
            },
        );
        if sessions.is_empty() {
            return;
        }
        for session in &sessions {
            session.shared.cancel();
            #[cfg(windows)]
            if let Some(job) = &session.job {
                job.terminate();
            }
            #[cfg(unix)]
            if let Some(pid) = session.pid {
                signal_session(pid, libc::SIGHUP);
            }
        }
        #[cfg(unix)]
        {
            std::thread::sleep(TERMINATE_GRACE);
            for session in &sessions {
                if let Some(pid) = session.pid {
                    signal_session(pid, libc::SIGKILL);
                }
            }
        }
        drop(sessions);
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        self.close_all();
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

    fn wait_for_exit(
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

    fn wait_for_output(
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
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        output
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
    fn shell_label_strips_directories_and_exe() {
        assert_eq!(shell_label("/bin/zsh"), "zsh");
        assert_eq!(shell_label("C:\\Windows\\powershell.exe"), "powershell");
        assert_eq!(shell_label("fish"), "fish");
        assert_eq!(shell_label(""), "Terminal");
    }

    #[test]
    fn default_shell_follows_platform_order() {
        let unix = default_shell(false, Some("/usr/bin/fish"), None, |name| {
            name == "/usr/bin/fish"
        });
        assert_eq!(unix.program, "/usr/bin/fish");
        let unix_fallback = default_shell(false, Some("  "), None, |_| false);
        assert_eq!(unix_fallback.program, "/bin/sh");
        /* A stale SHELL that no longer exists falls back. */
        let stale = default_shell(false, Some("/gone/fish"), None, |_| false);
        assert_eq!(stale.program, "/bin/sh");
        let windows = default_shell(true, None, Some("C:\\cmd.exe"), |name| {
            name == "powershell.exe"
        });
        assert_eq!(windows.program, "powershell.exe");
        let windows_comspec = default_shell(true, None, Some("C:\\cmd.exe"), |name| {
            name == "C:\\cmd.exe"
        });
        assert_eq!(windows_comspec.program, "C:\\cmd.exe");
        let stale_comspec = default_shell(true, None, Some("C:\\gone.exe"), |_| false);
        assert_eq!(stale_comspec.program, "cmd.exe");
        let windows_fallback = default_shell(true, None, None, |_| false);
        assert_eq!(windows_fallback.program, "cmd.exe");
    }

    #[test]
    fn configured_shell_and_args_are_exact_and_validated() {
        let spec = resolve_shell(Some("/bin/bash"), &[" -l ".to_owned()]).unwrap();
        assert_eq!(spec.program, "/bin/bash");
        /* Arguments are exact, spaces included. */
        assert_eq!(spec.args, vec![" -l ".to_owned()]);
        /* The program is never trimmed silently. */
        assert!(resolve_shell(Some(" /bin/bash "), &[]).is_err());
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
            resolve_cwd(Some(""), None, PathBuf::from("/tmp")).unwrap(),
            PathBuf::from("/tmp")
        );
        /* A whitespace folder name is exact, not trimmed away. */
        assert!(resolve_cwd(Some("  "), None, PathBuf::from("/tmp")).is_err());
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
        let directory =
            std::env::temp_dir().join(format!("palim-terminal-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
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
        /* The session is gone at once; delivery is cancelled
         * rather than reporting an exit to a closed tab. */
        assert!(manager.write(info.id, "echo late\n").is_err());
        assert!(manager.close(info.id).is_err());
        let _ = receiver;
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
                Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                    manager.acknowledge(id, seq);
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

    #[cfg(unix)]
    #[test]
    fn paste_to_a_non_reading_program_stays_responsive() {
        let manager = TerminalManager::default();
        let (sink, receiver) = collect_sink();
        let info = manager
            .spawn(&sh_request(&std::env::temp_dir()), Arc::clone(&sink))
            .unwrap();
        manager
            .write(info.id, "stty raw -echo\nsleep 60\n")
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        /* Paste far more than the pseudo-terminal and the
         * bounded writer queue can hold. Every call returns;
         * the queue eventually refuses plainly instead of
         * blocking the caller or growing without bound. */
        let chunk = "x".repeat(MAX_INPUT_BYTES);
        let started = std::time::Instant::now();
        let mut refused = false;
        for _ in 0..64 {
            match manager.write(info.id, &chunk) {
                Ok(()) => {}
                Err(error) => {
                    assert!(error.contains("queue is full"), "error: {error}");
                    refused = true;
                    break;
                }
            }
        }
        assert!(refused, "writer queue never filled");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "paste blocked for {:?}",
            started.elapsed()
        );
        /* Resize, spawn, and close all stay responsive while
         * the writer thread is blocked on the full terminal. */
        manager.resize(info.id, 100, 40).unwrap();
        let second = manager
            .spawn(&sh_request(&std::env::temp_dir()), sink)
            .unwrap();
        manager
            .write(second.id, "printf 'second-ok\\n'\nexit\n")
            .unwrap();
        let (output, _exit) = wait_for_exit(&manager, &receiver, second.id);
        assert!(output.contains("second-ok"), "output: {output}");
        manager.close(second.id).unwrap();
        manager.close(info.id).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unacknowledged_output_pauses_and_exit_follows_it() {
        let manager = TerminalManager::default();
        let (sink, receiver) = collect_sink();
        let info = manager
            .spawn(&sh_request(&std::env::temp_dir()), sink)
            .unwrap();
        manager
            .write(
                info.id,
                "head -c 262144 /dev/zero | tr '\\0' 'y'; printf '\\nslow-''done\\n'\nexit 9\n",
            )
            .unwrap();
        /* Receive exactly one window without acknowledging:
         * delivery must pause there, with no further chunk and
         * no exit overtaking the buffered output. */
        let mut window_chunks: Vec<(u64, Vec<u8>)> = Vec::new();
        while (window_chunks.len() as u64) < OUTPUT_WINDOW_CHUNKS {
            match receiver.recv_timeout(Duration::from_secs(15)) {
                Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                    window_chunks.push((seq, data));
                }
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        assert!(
            receiver.recv_timeout(Duration::from_millis(300)).is_err(),
            "delivery continued past the unacknowledged window"
        );
        /* Acknowledge and drain: every byte arrives, and the
         * exit follows the final output. */
        let mut total: usize = window_chunks.iter().map(|(_, data)| data.len()).sum();
        let mut saw_done = false;
        for (seq, data) in &window_chunks {
            manager.acknowledge(info.id, *seq);
            if String::from_utf8_lossy(data).contains("slow-done") {
                saw_done = true;
            }
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out draining slow output");
            match receiver.recv_timeout(remaining) {
                Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                    manager.acknowledge(id, seq);
                    total += data.len();
                    if String::from_utf8_lossy(&data).contains("slow-done") {
                        saw_done = true;
                    }
                }
                Ok(TerminalEvent::Exit { id, exit }) if id == info.id => {
                    assert!(saw_done, "exit overtook buffered output");
                    assert_eq!(exit.code, Some(9));
                    break;
                }
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        assert!(total >= 262_144, "total: {total}");
        manager.close(info.id).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn exit_is_reported_to_a_slow_consumer_within_the_max_wait() {
        let manager = TerminalManager::default();
        let (sink, receiver) = collect_sink();
        let info = manager
            .spawn(&sh_request(&std::env::temp_dir()), sink)
            .unwrap();
        manager
            .write(
                info.id,
                "head -c 262144 /dev/zero | tr '\\0' 'y'; printf '\\nslow-''done\\n'\nexit 7\n",
            )
            .unwrap();
        /* Take one window and acknowledge nothing. The exit
         * must still arrive within the maximum wait instead
         * of waiting for acknowledgements that may never come;
         * the buffered output follows once acknowledged. */
        let mut held: Vec<(u64, Vec<u8>)> = Vec::new();
        let mut exit_seen = None;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while exit_seen.is_none() {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "exit never reached a slow consumer");
            match receiver.recv_timeout(remaining) {
                Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                    held.push((seq, data));
                }
                Ok(TerminalEvent::Exit { id, exit }) if id == info.id => {
                    exit_seen = Some(exit);
                }
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        assert_eq!(exit_seen.map(|exit| exit.code), Some(Some(7)));
        assert_eq!(held.len() as u64, OUTPUT_WINDOW_CHUNKS);
        let mut total: usize = held.iter().map(|(_, data)| data.len()).sum();
        let mut saw_done = held
            .iter()
            .any(|(_, data)| String::from_utf8_lossy(data).contains("slow-done"));
        for (seq, _) in &held {
            manager.acknowledge(info.id, *seq);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while !saw_done || total < 262_144 {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "buffered output never followed");
            match receiver.recv_timeout(remaining) {
                Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                    manager.acknowledge(id, seq);
                    total += data.len();
                    if String::from_utf8_lossy(&data).contains("slow-done") {
                        saw_done = true;
                    }
                }
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        assert!(total >= 262_144, "total: {total}");
        manager.close(info.id).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn acknowledging_unsent_output_does_not_open_the_window() {
        let manager = TerminalManager::default();
        let (sink, receiver) = collect_sink();
        let info = manager
            .spawn(&sh_request(&std::env::temp_dir()), sink)
            .unwrap();
        /* Acknowledge far past anything sent, before and during
         * the burst. The window must still pause delivery. */
        manager.acknowledge(info.id, u64::MAX);
        manager
            .write(
                info.id,
                "head -c 262144 /dev/zero | tr '\\0' 'y'; printf '\\nclamp-''done\\n'\nexit 0\n",
            )
            .unwrap();
        /* Collect until delivery pauses. The early
         * acknowledgement clamped to whatever prompt output
         * had been sent, so at most one window past that may
         * arrive; the burst is far larger. */
        let mut window_chunks: Vec<(u64, Vec<u8>)> = Vec::new();
        loop {
            match receiver.recv_timeout(Duration::from_millis(500)) {
                Ok(TerminalEvent::Output { id, seq, data }) if id == info.id => {
                    window_chunks.push((seq, data));
                    assert!(
                        (window_chunks.len() as u64) <= OUTPUT_WINDOW_CHUNKS + 1,
                        "an acknowledgement of unsent output opened the window"
                    );
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(!window_chunks.is_empty());
        for (seq, _) in &window_chunks {
            manager.acknowledge(info.id, *seq);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out draining clamped output");
            match receiver.recv_timeout(remaining) {
                Ok(TerminalEvent::Output { id, seq, .. }) if id == info.id => {
                    manager.acknowledge(id, seq);
                }
                Ok(TerminalEvent::Exit { id, .. }) if id == info.id => break,
                Ok(_) => {}
                Err(error) => panic!("event channel failed: {error}"),
            }
        }
        manager.close(info.id).unwrap();
    }

    #[cfg(unix)]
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

    #[cfg(unix)]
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
}
