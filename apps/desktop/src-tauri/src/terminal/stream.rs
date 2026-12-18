use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use super::session::SessionShared;
use super::types::{
    EventSink, ExitInfo, TerminalEvent, INPUT_QUEUE_CHUNKS, OUTPUT_CHUNK_BYTES, OUTPUT_QUEUE_BYTES,
    OUTPUT_WINDOW_CHUNKS,
};
use super::{EXIT_GRACE, EXIT_IDLE, EXIT_MAX_WAIT};

pub(super) enum ReaderEvent {
    Chunk(Vec<u8>),
    End,
}

/// Bounded byte queue between the reader and delivery. The
/// reader blocks while the queued bytes fill the bound;
/// delivery never blocks taking from it. A chunk larger than
/// the bound still queues when the queue is empty, so one
/// chunk can never deadlock against its own size.
pub(super) struct ChunkQueue {
    pub(super) state: Mutex<ChunkQueueState>,
    pub(super) not_full: Condvar,
}

#[derive(Default)]
pub(super) struct ChunkQueueState {
    pub(super) events: VecDeque<ReaderEvent>,
    pub(super) bytes: usize,
}

impl ChunkQueue {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(ChunkQueueState::default()),
            not_full: Condvar::new(),
        }
    }

    /// Queues one chunk, blocking while the byte bound is
    /// full. Returns false when the session is cancelled
    /// while waiting, so a closed session's reader thread
    /// ends instead of blocking on a queue nobody drains.
    pub(super) fn push_chunk(&self, data: Vec<u8>, shared: &SessionShared) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        while state.bytes > 0 && state.bytes + data.len() > OUTPUT_QUEUE_BYTES {
            if shared.cancelled.load(Ordering::Acquire) {
                return false;
            }
            let Ok((next, _)) = self.not_full.wait_timeout(state, Duration::from_millis(50)) else {
                return false;
            };
            state = next;
        }
        state.bytes += data.len();
        state.events.push_back(ReaderEvent::Chunk(data));
        true
    }

    pub(super) fn push_end(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.events.push_back(ReaderEvent::End);
        }
        self.not_full.notify_all();
    }

    pub(super) fn try_pop(&self) -> Option<ReaderEvent> {
        let mut state = self.state.lock().ok()?;
        let event = state.events.pop_front()?;
        if let ReaderEvent::Chunk(data) = &event {
            state.bytes = state.bytes.saturating_sub(data.len());
        }
        drop(state);
        self.not_full.notify_all();
        Some(event)
    }
}

/// Streams one session's output to `sink` and reports its exit.
///
/// Reader -> bounded byte queue -> delivery -> interface, with
/// an acknowledgement window on the last hop. The reader
/// blocks when the queue's byte bound is full and delivery
/// blocks when the window is unacknowledged; both fill the
/// pseudo-terminal buffer and
/// block the producing program: backpressure instead of an
/// unbounded queue in either process. The exit is reported
/// only after buffered output has been delivered and
/// acknowledged, but never longer than `EXIT_MAX_WAIT` even
/// when the consumer is slow; output a grandchild writes
/// afterwards is still delivered, after the exit, where
/// the pseudo-terminal keeps reporting it (on macOS the
/// reader sees end-of-output when the leader exits).
/// Delivery blocks on a condition variable between events.
pub(super) fn stream_session(
    id: u64,
    reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    shared: Arc<SessionShared>,
    sink: EventSink,
) {
    let chunk_queue = Arc::new(ChunkQueue::new());
    let (exit_sender, exit_receiver) = channel::<ExitInfo>();

    let reader_shared = Arc::clone(&shared);
    let reader_queue = Arc::clone(&chunk_queue);
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buffer = vec![0_u8; OUTPUT_CHUNK_BYTES];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(count) => {
                    if !reader_queue.push_chunk(buffer[..count].to_vec(), &reader_shared) {
                        reader_shared.wake.notify();
                        return;
                    }
                    reader_shared.wake.notify();
                }
            }
        }
        reader_queue.push_end();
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
        deliver_session(id, &chunk_queue, &exit_receiver, &shared, &sink);
    });
}

/// Delivery half of [`stream_session`]: sends output within
/// the acknowledgement window and reports the exit after
/// buffered output, bounded by `EXIT_MAX_WAIT`, as documented
/// there.
pub(super) fn deliver_session(
    id: u64,
    chunk_queue: &ChunkQueue,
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
         * window and the rest waits in the bounded byte queue
         * and the pseudo-terminal buffer. */
        while !reader_ended && (pending.len() as u64) + unacknowledged < OUTPUT_WINDOW_CHUNKS {
            match chunk_queue.try_pop() {
                Some(ReaderEvent::Chunk(data)) => {
                    pending.push_back(data);
                    last_chunk_at = Instant::now();
                    progressed = true;
                }
                Some(ReaderEvent::End) => {
                    reader_ended = true;
                    progressed = true;
                }
                None => break,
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
pub(super) fn spawn_writer(mut writer: Box<dyn Write + Send>) -> SyncSender<Vec<u8>> {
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
