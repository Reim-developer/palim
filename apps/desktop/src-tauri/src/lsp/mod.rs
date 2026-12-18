//! Language-server client: Pyright for Python, vtsls for
//! JavaScript and TypeScript.
//!
//! Networking and subprocesses belong to the Rust backend, never
//! the webview (whose network process is evicted after load), so
//! the servers run here over stdio JSON-RPC with `Content-Length`
//! framing. Documents sync in full on open and on every edit;
//! code files are small next to the logs the piece table is built
//! for, and a size cap keeps a pathological file out of the
//! server instead of stalling edits. Positions cross this module
//! in editor columns (Unicode scalar counts); LSP speaks UTF-16
//! code units, and conversion happens here against the line text.

use std::time::Duration;

mod discovery;
mod kind;
mod manager;
mod normalize;
mod server;
#[cfg(test)]
mod tests;
mod types;

pub use manager::LspManager;
pub use types::{LspCompletion, LspDiagnostic, LspHover, LspLocation, LspStatus, Snapshot};

/// Documents past this size stay out of the language server:
/// full-sync per keystroke would cost more than the analysis.
const MAX_SYNC_BYTES: usize = 4 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const COMPLETION_LIMIT: usize = 100;
