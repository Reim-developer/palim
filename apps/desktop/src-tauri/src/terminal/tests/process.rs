#[cfg(target_os = "linux")]
use super::super::process::{
    parse_proc_stat, process_start_time, select_session_members, LeaderIdentity, ProcEntry,
};
#[cfg(target_os = "linux")]
use super::*;

#[cfg(target_os = "linux")]
#[test]
fn proc_stat_parsing_survives_a_hostile_command_name() {
    /* comm holds spaces and parentheses; session is field
     * 6 overall, starttime field 22. */
    let stat = "4242 (weird ) name (x) S 1 4242 4242 0 -1 4194304 \
                100 0 0 0 10 5 0 0 20 0 1 0 987654 1000000";
    let entry = parse_proc_stat(4242, stat).unwrap();
    assert_eq!(entry.session, 4242);
    assert_eq!(entry.start_time, 987_654);
    assert!(parse_proc_stat(1, "not a stat").is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn a_reused_leader_pid_is_never_selected_for_signalling() {
    let leader = LeaderIdentity {
        pid: 100,
        start_time: Some(1000),
    };
    let member = |pid: i32, session: u32, start_time: u64| ProcEntry {
        pid,
        session,
        start_time,
    };
    /* Leader alive and verified: the whole session. */
    let alive = vec![
        member(100, 100, 1000),
        member(101, 100, 1100),
        member(200, 200, 1100),
    ];
    assert_eq!(select_session_members(&alive, leader).len(), 2);
    /* Leader exited long ago, session members remain, pid
     * not reused: the members still end with the tab. */
    let orphaned = vec![member(101, 100, 1100), member(102, 100, 5000)];
    assert_eq!(select_session_members(&orphaned, leader).len(), 2);
    /* Pid reused by a stranger who leads its own session
     * with the same id: the stranger and anything started
     * after it are never selected; original members
     * started before the stranger still are. */
    let reused = vec![
        member(100, 100, 9000),
        member(101, 100, 1100),
        member(103, 100, 9500),
    ];
    assert_eq!(
        select_session_members(&reused, leader),
        vec![member(101, 100, 1100)]
    );
    /* No recorded start time: identity cannot be
     * verified, so nothing is selected, whether the
     * leader pid is present or only members remain. A
     * session id alone could be a stranger's after pid
     * reuse; cleanup fails closed. */
    let unverified = LeaderIdentity {
        pid: 100,
        start_time: None,
    };
    assert_eq!(select_session_members(&alive, unverified), Vec::new());
    assert_eq!(select_session_members(&orphaned, unverified), Vec::new());
    assert_eq!(select_session_members(&reused, unverified), Vec::new());
}

#[cfg(target_os = "linux")]
#[test]
fn spawn_records_the_leader_start_time() {
    let manager = TerminalManager::default();
    let (sink, _receiver) = collect_sink();
    let info = manager
        .spawn(&sh_request(&std::env::temp_dir()), sink)
        .unwrap();
    let leader = manager
        .registry
        .lock()
        .unwrap()
        .sessions
        .get(&info.id)
        .unwrap()
        .leader
        .unwrap();
    let (pid, recorded) = (leader.pid, leader.start_time);
    assert!(recorded.is_some());
    assert_eq!(recorded, process_start_time(pid));
    manager.close(info.id).unwrap();
}
