#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Palim core: a piece-table text engine over a memory-mapped original
//! buffer, with transactional undo and a durable write-ahead journal.
//!
//! The design goal is that text is never lost: every edit is appended to
//! an on-disk journal and flushed before it is applied in memory, a torn
//! journal tail is detected by checksum and ignored on recovery, and
//! saving replaces the file atomically.
//!
//! # Example
//!
//! ```
//! use palim_core::PieceTable;
//!
//! let mut table = PieceTable::from_text("hello");
//! table.insert(5, " world").unwrap();
//! assert_eq!(table.text().unwrap(), "hello world");
//! table.undo();
//! assert_eq!(table.text().unwrap(), "hello");
//! ```

mod buffer;
mod document;
mod encoding;
mod error;
mod journal;
mod merge;
mod settings;
mod source;
mod transaction;

pub use buffer::{Edit, PieceTable};
pub use document::{Document, Recovery, TailPoll};
pub use encoding::{detect, Detection, LineEnding, TextEncoding};
pub use error::{Error, Result};
pub use journal::{BaseFingerprint, Journal, Replay};
pub use merge::{
    merge3, MergeConflict, MergeError, MergeOptions, MergeOutcome, MergeSegment, MergeUnit,
    Resolution,
};
pub use settings::{
    ensure_settings, is_workspace_settings_path, load_settings, user_settings_path,
    workspace_settings_path, write_settings, SettingsFile, SettingsFiles, SettingsScope,
    SETTINGS_TEMPLATE,
};
pub use source::ByteSource;
pub use transaction::{
    AppliedDocument, AppliedTransaction, ContentHash, DocumentFailure, DocumentPlan, EditFailure,
    FailureKind, MultiDocumentTransaction, TransactionError, TransactionLimits, VerifiedEdit,
    VerifiedTransaction,
};
