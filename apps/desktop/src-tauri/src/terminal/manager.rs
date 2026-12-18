use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::TrySendError;
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};

#[cfg(unix)]
use super::process::{has_live_members, signal_session, LeaderIdentity};
#[cfg(windows)]
use super::session::JobHandle;
use super::session::{PendingTermination, Registry, ReservationGuard, Session, SessionShared};
use super::shell::{clamp_size, home_directory, resolve_cwd, resolve_shell};
use super::stream::{spawn_writer, stream_session};
use super::types::{EventSink, SessionInfo, SpawnRequest, MAX_INPUT_BYTES, MAX_SESSIONS};
#[cfg(unix)]
use super::TERMINATE_GRACE;

/// Every live and exited-but-unclosed terminal session. Ids are
/// stable and never reused, so a late event for a closed session
/// can never land in a newer one.
#[derive(Clone, Default)]
pub struct TerminalManager {
    pub(super) registry: Arc<Mutex<Registry>>,
}

impl TerminalManager {
    /// Terminates a removed session's process tree. The shell
    /// may already have exited while a grandchild still runs
    /// in its session or job; closing the tab ends the
    /// grandchild too, within the identification limits
    /// documented on `signal_session`. On Unix the pending
    /// escalation is registered before `SIGHUP` is sent, so
    /// `close_all_for_exit` can finish it when the
    /// application quits within the grace period.
    #[cfg_attr(windows, allow(clippy::unused_self))]
    pub(super) fn terminate(&self, session: &Session) {
        session.shared.cancel();
        #[cfg(windows)]
        session.job.terminate();
        #[cfg(unix)]
        if let Some(leader) = session.leader {
            let deadline = Instant::now() + TERMINATE_GRACE;
            let token = self.registry.lock().map_or(0, |mut registry| {
                registry.next_pending_token += 1;
                let token = registry.next_pending_token;
                registry.pending.push(PendingTermination {
                    token,
                    leader,
                    shared: Arc::clone(&session.shared),
                    deadline,
                });
                token
            });
            signal_session(leader, session.shared.exited(), libc::SIGHUP);
            let shared = Arc::clone(&session.shared);
            let registry = Arc::clone(&self.registry);
            std::thread::spawn(move || {
                std::thread::sleep(TERMINATE_GRACE);
                /* Rescan and re-verify: processes started
                 * during the grace period are in the same
                 * session and end too, and a leader pid reused
                 * in the meantime is not signalled. When
                 * close_all_for_exit already finished this
                 * escalation the record is gone and the rescan
                 * finds nothing of ours to signal. */
                signal_session(leader, shared.exited(), libc::SIGKILL);
                if let Ok(mut registry) = registry.lock() {
                    registry.pending.retain(|pending| pending.token != token);
                }
            });
            return;
        }
        if let Ok(mut killer) = session.killer.lock() {
            let _ = killer.kill();
        }
    }

    pub(super) fn lock(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.registry
            .lock()
            .map_err(|_| "terminal state is unavailable".to_owned())
    }

    /// Starts a session and streams its output to `sink`.
    #[cfg_attr(windows, allow(clippy::manual_let_else, clippy::single_match_else))]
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
        let leader = child.process_id().map(LeaderIdentity::record);
        #[cfg(windows)]
        let job = match child.as_raw_handle().and_then(JobHandle::assign) {
            Some(job) => job,
            None => {
                /* Without the job object the process tree
                 * could not be terminated on close. Refuse
                 * plainly instead of starting a session whose
                 * cleanup would silently not happen. */
                let mut killer = child.clone_killer();
                let _ = killer.kill();
                return Err(format!(
                    "could not start shell {}: could not assign it to a process job",
                    spec.program
                ));
            }
        };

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
            leader,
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
                self.terminate(&session);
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
        self.terminate(&session);
        // Dropping the master and the input sender closes the
        // pseudo-terminal; the reader then ends and delivery
        // stops at the cancellation flag.
        drop(session);
        Ok(())
    }

    /// Closes every session. Used when the application exits so
    /// no shell or grandchild outlives it, within the
    /// identification limits documented at the top of this
    /// module.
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
            self.terminate(session);
        }
        drop(sessions);
    }

    /// Closes every session and waits briefly for processes
    /// that ignore `SIGHUP`, for application exit where
    /// detached escalation threads would die with the process.
    /// Terminations still pending from tabs closed within
    /// their grace period are finished here too, so closing a
    /// tab and immediately quitting cannot strand a
    /// `SIGHUP`-resistant grandchild. When everything has
    /// already exited the grace period is skipped entirely,
    /// and it ends early once the last process is gone.
    pub fn close_all_for_exit(&self) {
        let (sessions, pending): (Vec<Session>, Vec<PendingTermination>) =
            self.registry.lock().map_or_else(
                |_| (Vec::new(), Vec::new()),
                |mut registry| {
                    (
                        std::mem::take(&mut registry.sessions)
                            .into_values()
                            .collect(),
                        std::mem::take(&mut registry.pending),
                    )
                },
            );
        if sessions.is_empty() && pending.is_empty() {
            return;
        }
        for session in &sessions {
            session.shared.cancel();
            #[cfg(windows)]
            session.job.terminate();
            #[cfg(unix)]
            if let Some(leader) = session.leader {
                signal_session(leader, session.shared.exited(), libc::SIGHUP);
            }
        }
        #[cfg(unix)]
        {
            /* Sessions closed here get a full grace period;
             * pending terminations keep the deadline from
             * when their tab closed. Wait for whichever ends
             * last, but only while something still runs. */
            let mut deadline = pending
                .iter()
                .map(|pending| pending.deadline)
                .max()
                .unwrap_or_else(Instant::now);
            if !sessions.is_empty() {
                deadline = deadline.max(Instant::now() + TERMINATE_GRACE);
            }
            let any_live = || {
                sessions
                    .iter()
                    .any(|session| has_live_members(session.leader, &session.shared))
                    || pending
                        .iter()
                        .any(|pending| has_live_members(Some(pending.leader), &pending.shared))
            };
            while any_live() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
            for session in &sessions {
                if let Some(leader) = session.leader {
                    /* Rescan and re-verify before SIGKILL, as
                     * in terminate. */
                    signal_session(leader, session.shared.exited(), libc::SIGKILL);
                }
            }
            for pending in &pending {
                signal_session(pending.leader, pending.shared.exited(), libc::SIGKILL);
            }
        }
        #[cfg(not(unix))]
        drop(pending);
        drop(sessions);
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        self.close_all();
    }
}
