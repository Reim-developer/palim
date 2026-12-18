#[cfg(unix)]
use super::session::SessionShared;

#[cfg(unix)]
pub(super) fn signal_process_group(pid: u32, signal: i32) {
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

/// The shell leader's identity: its pid plus, on Linux, its
/// start time from `/proc`. A pid alone is not an identity:
/// after the shell exits and is reaped, the pid can be reused
/// by an unrelated process, and signalling it would kill a
/// stranger. The start time distinguishes the two.
#[cfg(unix)]
#[derive(Clone, Copy)]
pub(super) struct LeaderIdentity {
    pub(super) pid: u32,
    #[cfg(target_os = "linux")]
    pub(super) start_time: Option<u64>,
}

#[cfg(unix)]
impl LeaderIdentity {
    #[cfg_attr(not(target_os = "linux"), allow(clippy::missing_const_for_fn))]
    pub(super) fn record(pid: u32) -> Self {
        Self {
            pid,
            #[cfg(target_os = "linux")]
            start_time: process_start_time(pid),
        }
    }
}

/// One process as `/proc` reports it: enough to decide
/// whether it belongs to a session and whether it is the
/// process a pid named when it was scanned.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ProcEntry {
    pub(super) pid: i32,
    pub(super) session: u32,
    pub(super) start_time: u64,
}

/// Parses `/proc/<pid>/stat`. Fields after the parenthesized
/// command name: state, ppid, pgrp, session, then sixteen
/// more fields before starttime (field 22 overall). The
/// command name may contain spaces and parentheses, so split
/// after the last closing parenthesis.
#[cfg(target_os = "linux")]
pub(super) fn parse_proc_stat(pid: i32, stat: &str) -> Option<ProcEntry> {
    let rest = stat.rsplit_once(')').map(|(_, rest)| rest)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    Some(ProcEntry {
        pid,
        session: fields.get(3)?.parse().ok()?,
        start_time: fields.get(19)?.parse().ok()?,
    })
}

#[cfg(target_os = "linux")]
pub(super) fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let pid = i32::try_from(pid).ok()?;
    parse_proc_stat(pid, &stat).map(|entry| entry.start_time)
}

#[cfg(target_os = "linux")]
pub(super) fn proc_entries() -> Vec<ProcEntry> {
    let mut entries = Vec::new();
    let Ok(directory) = std::fs::read_dir("/proc") else {
        return entries;
    };
    for entry in directory.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Ok(pid) = name.parse::<i32>() else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        if let Some(parsed) = parse_proc_stat(pid, &stat) {
            entries.push(parsed);
        }
    }
    entries
}

/// The processes that may be signalled for a session, from
/// one `/proc` scan. Job control puts each shell job in its
/// own process group, so the leader's group alone does not
/// cover grandchildren; the session does.
///
/// When the leader pid now names a process with a different
/// start time, the pid was reused after the shell exited:
/// that process and anything started after it may belong to
/// the stranger's session and are never signalled. Members
/// started before the stranger cannot belong to its session
/// (a session is joined only by fork), so they are the
/// original session's and still end with the tab.
///
/// Without a recorded start time the leader's identity
/// cannot be verified at all, so nothing is selected: a
/// session id alone could name a stranger's session after
/// pid reuse, and signalling it would kill strangers.
/// Cleanup fails closed instead.
#[cfg(target_os = "linux")]
pub(super) fn select_session_members(
    entries: &[ProcEntry],
    leader: LeaderIdentity,
) -> Vec<ProcEntry> {
    let Some(recorded) = leader.start_time else {
        return Vec::new();
    };
    let leader_entry = entries
        .iter()
        .find(|entry| entry.pid == i32::try_from(leader.pid).unwrap_or(-1));
    let reused_since = match leader_entry {
        Some(entry) if entry.start_time != recorded => Some(entry.start_time),
        _ => None,
    };
    entries
        .iter()
        .copied()
        .filter(|entry| entry.session == leader.pid)
        .filter(|entry| reused_since.is_none_or(|since| entry.start_time < since))
        .collect()
}

/// Signals one scanned member. A pidfd pins the process
/// across the verify-then-signal gap: the pidfd is opened
/// first, identity is re-read, and the signal goes through
/// the pidfd, so a member that exits and whose pid is reused
/// in between is never signalled by mistake. Without pidfd
/// support the identity is re-read immediately before
/// `kill`, which narrows the same gap to the syscall.
#[cfg(target_os = "linux")]
pub(super) fn signal_member(member: ProcEntry, signal: i32) {
    // SAFETY: pidfd_open on a scanned pid; failure only means
    // the process is gone or pidfd is unsupported.
    let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, member.pid, 0) };
    let still_same = std::fs::read_to_string(format!("/proc/{}/stat", member.pid))
        .ok()
        .and_then(|stat| parse_proc_stat(member.pid, &stat))
        .is_some_and(|entry| entry == member);
    if !still_same {
        if pidfd >= 0 {
            // SAFETY: the pidfd was just opened by this call.
            unsafe {
                libc::close(i32::try_from(pidfd).unwrap_or(-1));
            }
        }
        return;
    }
    if pidfd >= 0 {
        let fd = i32::try_from(pidfd).unwrap_or(-1);
        // SAFETY: pidfd_send_signal on the pinned process.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd,
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            );
            libc::close(fd);
        }
    } else {
        // SAFETY: identity was re-read immediately above; an
        // absent process only yields ESRCH.
        unsafe {
            libc::kill(member.pid, signal);
        }
    }
}

/// Signals a session's processes. On Linux the scan is
/// verified against the leader's recorded start time before
/// `SIGHUP`, again before `SIGKILL`, and on every rescan, so
/// a reused leader pid is never signalled, and members are
/// signalled individually through a pidfd: a process-group
/// signal would race the leader exiting and its pid being
/// reused between verification and the signal. A process
/// forked after the final scan can still escape, as it can
/// from every terminal; the grace-period rescan narrows
/// that window to the last moments before `SIGKILL`. With
/// no recorded start time nothing is signalled on Linux
/// while procfs is readable: identity fails closed.
///
/// On other Unix platforms, and on Linux without procfs,
/// there is no start-time identity, so only the leader's
/// process group is signalled, and only while the leader
/// still runs. That check cannot be made atomic with the
/// signal: a leader that exits, is reaped, and whose pid is
/// reused as a new session leader in the gap could have its
/// group signalled by mistake. The window is the gap
/// between the exit check and one syscall, and
/// grandchildren in their own job groups are not reachable
/// there in any case.
#[cfg(unix)]
pub(super) fn signal_session(leader: LeaderIdentity, leader_exited: bool, signal: i32) {
    #[cfg(target_os = "linux")]
    {
        let entries = proc_entries();
        if entries.is_empty() {
            /* No procfs: fall back to the group while the
             * leader runs, as on other Unix platforms. */
            if !leader_exited {
                signal_process_group(leader.pid, signal);
            }
            return;
        }
        for member in select_session_members(&entries, leader) {
            signal_member(member, signal);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if !leader_exited {
            signal_process_group(leader.pid, signal);
        }
    }
}

/// Whether anything signalled for this session still runs,
/// so a grace period is worth waiting out.
#[cfg(unix)]
pub(super) fn has_live_members(leader: Option<LeaderIdentity>, shared: &SessionShared) -> bool {
    let Some(leader) = leader else {
        return !shared.exited();
    };
    #[cfg(target_os = "linux")]
    {
        let entries = proc_entries();
        if entries.is_empty() {
            return !shared.exited();
        }
        !select_session_members(&entries, leader).is_empty()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = leader;
        !shared.exited()
    }
}
