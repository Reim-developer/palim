use super::super::session::SessionShared;
use super::super::stream::{ChunkQueue, ReaderEvent};
use super::*;
use std::sync::Arc;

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

#[test]
fn output_queue_is_bounded_in_bytes_not_chunks() {
    /* Many small reads totalling the byte bound queue
     * without blocking, however they are chunked; one
     * more chunk blocks until delivery takes bytes out.
     * A chunk-count bound would block far earlier when
     * reads are small, which is what made the slow
     * consumer exit test depend on read sizes. */
    let queue = Arc::new(ChunkQueue::new());
    let shared = Arc::new(SessionShared::new());
    let small = 256_usize;
    let count = OUTPUT_QUEUE_BYTES / small;
    let producer_queue = Arc::clone(&queue);
    let producer_shared = Arc::clone(&shared);
    let (done_sender, done_receiver) = channel();
    std::thread::spawn(move || {
        for _ in 0..count {
            assert!(producer_queue.push_chunk(vec![b'y'; small], &producer_shared));
        }
        let _ = done_sender.send(());
        assert!(producer_queue.push_chunk(vec![b'z'; small], &producer_shared));
        let _ = done_sender.send(());
    });
    done_receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("small chunks totalling the byte bound must queue");
    assert!(
        done_receiver
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "a chunk past the byte bound queued without blocking"
    );
    match queue.try_pop() {
        Some(ReaderEvent::Chunk(data)) => assert_eq!(data.len(), small),
        _ => panic!("expected a queued chunk"),
    }
    done_receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("blocked chunk must queue once bytes are taken");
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
     * the buffered output follows once acknowledged. The
     * producer finishes deterministically however the
     * pseudo-terminal chunks its reads: the reader queue
     * is bounded in bytes and holds the whole burst, so
     * the shell exits even though the window is stalled. */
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
    assert_ne!(window_chunks.len(), 0);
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
