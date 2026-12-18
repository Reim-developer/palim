use std::sync::Arc;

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
/// Output bytes buffered between the reader and delivery.
/// The bound is bytes, not chunks: pseudo-terminal reads may
/// be far smaller than a chunk under load, and a chunk-count
/// bound would then hold far less output than intended, so
/// whether a producer finishes would depend on read sizes.
pub const OUTPUT_QUEUE_BYTES: usize = 64 * OUTPUT_CHUNK_BYTES;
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
