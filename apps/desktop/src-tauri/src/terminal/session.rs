use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{ChildKiller, MasterPty};

#[cfg(unix)]
use super::process::LeaderIdentity;
use super::types::ExitInfo;

/// Wakes the delivery thread when anything it waits on
/// changes: a chunk, the exit, an acknowledgement, or
/// cancellation. The generation counter makes a wakeup
/// impossible to miss between checking state and waiting, so
/// delivery blocks on a condition variable instead of
/// polling.
pub(super) struct Wake {
    pub(super) generation: Mutex<u64>,
    pub(super) condvar: Condvar,
}

impl Wake {
    pub(super) const fn new() -> Self {
        Self {
            generation: Mutex::new(0),
            condvar: Condvar::new(),
        }
    }

    pub(super) fn notify(&self) {
        if let Ok(mut generation) = self.generation.lock() {
            *generation = generation.wrapping_add(1);
        }
        self.condvar.notify_all();
    }

    pub(super) fn generation(&self) -> u64 {
        self.generation.lock().map_or(0, |generation| *generation)
    }

    /// Waits until the generation moves past `seen` or
    /// `timeout` passes, whichever comes first.
    pub(super) fn wait_since(&self, seen: u64, timeout: Duration) {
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
pub(super) struct SessionShared {
    pub(super) acknowledged_seq: AtomicU64,
    /// Highest sequence delivery has sent. Acknowledgements
    /// clamp to it, so acknowledging output that was never
    /// sent cannot open the window for future output.
    pub(super) sent_seq: AtomicU64,
    pub(super) cancelled: AtomicBool,
    pub(super) exit: Mutex<Option<ExitInfo>>,
    pub(super) wake: Wake,
}

impl SessionShared {
    pub(super) const fn new() -> Self {
        Self {
            acknowledged_seq: AtomicU64::new(0),
            sent_seq: AtomicU64::new(0),
            cancelled: AtomicBool::new(false),
            exit: Mutex::new(None),
            wake: Wake::new(),
        }
    }

    pub(super) fn exited(&self) -> bool {
        self.exit.lock().is_ok_and(|exit| exit.is_some())
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.wake.notify();
    }
}

/// A Windows job object holding the session process tree.
/// `KILL_ON_JOB_CLOSE` also covers application exit: when this
/// process dies, the operating system closes the handle and
/// terminates every process in the job. The shell is assigned
/// after it spawns, because the pseudo-terminal API offers no
/// suspended spawn: a shell that exits instantly, or spawns a
/// grandchild before assignment completes, can leave that
/// grandchild outside the job, and it then escapes cleanup.
#[cfg(windows)]
pub(super) struct JobHandle(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a job handle may be used from any thread; the wrapper
// owns it exclusively and closes it exactly once on drop.
#[cfg(windows)]
unsafe impl Send for JobHandle {}
#[cfg(windows)]
unsafe impl Sync for JobHandle {}

#[cfg(windows)]
impl JobHandle {
    pub(super) fn assign(process: std::os::windows::io::RawHandle) -> Option<Self> {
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

    pub(super) fn terminate(&self) {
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

pub(super) struct Session {
    pub(super) master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    pub(super) input: SyncSender<Vec<u8>>,
    pub(super) shared: Arc<SessionShared>,
    #[cfg(unix)]
    pub(super) leader: Option<LeaderIdentity>,
    pub(super) killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    #[cfg(windows)]
    pub(super) job: JobHandle,
}

/// A session closed while its grace period still runs: the
/// `SIGHUP` is sent and the `SIGKILL` escalation is pending
/// on a detached thread. Tracked in the registry so quitting
/// within the grace period can finish the escalation itself
/// instead of the thread dying with the process and leaving
/// a `SIGHUP`-resistant grandchild behind.
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) struct PendingTermination {
    pub(super) token: u64,
    #[cfg(unix)]
    pub(super) leader: LeaderIdentity,
    pub(super) shared: Arc<SessionShared>,
    pub(super) deadline: Instant,
}

#[derive(Default)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(super) struct Registry {
    pub(super) sessions: BTreeMap<u64, Session>,
    /// Slots reserved by spawns in progress. The cap counts
    /// sessions plus reservations, so concurrent spawns cannot
    /// race past it.
    pub(super) reservations: usize,
    pub(super) next_id: u64,
    pub(super) pending: Vec<PendingTermination>,
    pub(super) next_pending_token: u64,
}

/// Releases a spawn reservation unless it was converted into a
/// session, so every failure path frees the slot.
pub(super) struct ReservationGuard {
    pub(super) registry: Arc<Mutex<Registry>>,
    pub(super) armed: bool,
}

impl ReservationGuard {
    pub(super) const fn disarm(&mut self) {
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
