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

mod actions;
mod apply;
mod discovery;
mod edit;
mod features;
mod kind;
mod manager;
mod normalize;
mod reader;
mod server;
mod signature;
/// Serializes tests that set or read the Pyright binary
/// env override: the fake-server test points it at a script,
/// and the live Pyright test must not spawn that script.
#[cfg(test)]
pub(crate) static PYRIGHT_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fake_server;
#[cfg(test)]
mod tests_features;
#[cfg(test)]
mod tests_integration;
mod types;

pub use apply::prepare_edits;
pub use edit::{canonical_path_key, validate_workspace_edit};
pub use features::CodeActionRange;
pub use manager::LspManager;
pub use types::{
    LspApplySummary, LspCodeAction, LspCommand, LspCompletion, LspDiagnostic, LspHover,
    LspLocation, LspPrepareRename, LspSignatureHelp, LspStatus, LspWorkspaceEdit, Snapshot,
};
#[cfg(test)]
pub use types::{LspFileEdits, LspTextEdit};

/// Documents past this size stay out of the language server:
/// full-sync per keystroke would cost more than the analysis.
const MAX_SYNC_BYTES: usize = 4 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const COMPLETION_LIMIT: usize = 100;

/// Bounds on server payloads beyond the framed-message cap in
/// `server`. A language server is a subprocess, not a trusted
/// peer: counts and text sizes are checked before anything is
/// handed to the frontend or applied to a document. Display
/// text is truncated at these caps; an edit past them is
/// refused whole, never truncated into a different edit.
const LOCATION_LIMIT: usize = 100;
const EDIT_FILE_LIMIT: usize = 100;
const EDIT_LIMIT: usize = 1000;
const EDIT_TEXT_BYTES_LIMIT: usize = 1024 * 1024;
const CODE_ACTION_LIMIT: usize = 100;
const SIGNATURE_LIMIT: usize = 20;
const PARAMETER_LIMIT: usize = 100;
const DISPLAY_TEXT_LIMIT: usize = 2000;
const OPAQUE_JSON_BYTES_LIMIT: usize = 64 * 1024;
/// One completion's insert text. Past this the item is
/// dropped whole, never truncated into a different edit.
const COMPLETION_INSERT_BYTES_LIMIT: usize = 64 * 1024;
/// Location targets: total line text retained across every
/// target file, and total bytes scanned looking for those
/// lines. Per-file reads are bounded by `MAX_SYNC_BYTES` on
/// top of these, so `LOCATION_LIMIT` distinct large files
/// cannot multiply into an unbounded cache or scan.
const LOCATION_CACHE_BYTES_LIMIT: usize = 4 * 1024 * 1024;
const LOCATION_SCAN_BYTES_LIMIT: usize = 32 * 1024 * 1024;
/// Distinct URIs with stored diagnostics, per server. A
/// publish for a new URI past this is dropped; updates to a
/// stored URI always land.
const DIAGNOSTICS_URI_LIMIT: usize = 1024;
/// `workspace/configuration` items answered per request.
const CONFIGURATION_ITEM_LIMIT: usize = 1024;
