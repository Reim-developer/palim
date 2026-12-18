//! Verified agent transactions.
//!
//! An agent (or any automated editor) proposes a
//! [`VerifiedTransaction`]: a set of edits in original-document
//! coordinates, each carrying the exact text it expects to replace,
//! optionally guarded by a [`ContentHash`] precondition over the
//! whole document. Nothing is applied on trust.
//!
//! Application is validate-all-then-apply: every edit is checked
//! against the current document first, all failures are reported
//! together, and only a fully valid transaction is applied, as one
//! undo step. A transaction that fails validation changes nothing.
//! [`AppliedTransaction`] carries the inverse transaction, and
//! rollback is itself verified: it refuses to run over a document
//! that no longer matches the applied result, so rolling back can
//! never silently overwrite later edits.
//!
//! [`MultiDocumentTransaction`] extends the same contract across
//! documents: all documents validate before any is touched. If a
//! journal write fails partway through applying, documents already
//! applied are rolled back with their verified inverses and the
//! error says so; cross-file atomicity beyond that compensating
//! rollback is not claimed.
//!
//! Resource use is bounded by [`TransactionLimits`]; oversized
//! proposals fail validation before any document is examined.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::ops::Range;

use sha2::{Digest, Sha256};

use crate::buffer::{Edit, PieceTable};
use crate::document::Document;
use crate::error::Error;

/// SHA-256 of a document's exact text.
///
/// Used as a transaction precondition and as proof of the state a
/// rollback expects. The digest is over the UTF-8 bytes of the
/// text as held in the document, before any encoding or
/// line-ending conversion on save.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// Hashes `text`.
    #[must_use]
    pub fn of_text(text: &str) -> Self {
        Self::of_bytes(text.as_bytes())
    }

    /// Hashes raw bytes. For document preconditions prefer
    /// [`ContentHash::of_text`] or [`ContentHash::of_table`], which
    /// hash the same bytes the document holds.
    #[must_use]
    pub fn of_bytes(bytes: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        Self(hasher.finalize().into())
    }

    /// Hashes a document's current bytes without materializing
    /// them: pieces stream into the hasher, so hashing a huge
    /// document costs time but not a second copy in memory.
    #[must_use]
    pub fn of_table(table: &PieceTable) -> Self {
        struct HasherWriter<'a>(&'a mut Sha256);
        impl std::io::Write for HasherWriter<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.update(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut hasher = Sha256::new();
        /* Writing to the hasher cannot fail. */
        let _ = table.write_to(&mut HasherWriter(&mut hasher));
        Self(hasher.finalize().into())
    }

    /// Parses a 64-character lowercase or uppercase hex digest, as
    /// produced by [`fmt::Display`].
    ///
    /// # Errors
    ///
    /// Returns [`TransactionError::InvalidHash`] for any other
    /// shape; a malformed precondition is never treated as absent.
    pub fn from_hex(hex: &str) -> Result<Self, TransactionError> {
        let bytes = hex.as_bytes();
        if bytes.len() != 64 {
            return Err(TransactionError::InvalidHash);
        }
        let mut digest = [0_u8; 32];
        for (index, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
            let high = hex_value(pair[0]).ok_or(TransactionError::InvalidHash)?;
            let low = hex_value(pair[1]).ok_or(TransactionError::InvalidHash)?;
            digest[index] = (high << 4) | low;
        }
        Ok(Self(digest))
    }

    /// The raw digest bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

const fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// One proposed edit, in original-document coordinates.
///
/// All edits in a transaction use the coordinates of the document
/// as the proposer read it; they must not overlap, and application
/// order is derived from the ranges, not from list order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedEdit {
    /// Byte range to replace. An empty range inserts at that point.
    pub range: Range<usize>,
    /// Exact text currently in `range`. Empty for an insertion.
    /// This is checked, never trusted.
    pub expected: String,
    /// Text to put in place of `expected`.
    pub replacement: String,
}

impl VerifiedEdit {
    /// An insertion of `replacement` at byte `position`.
    #[must_use]
    pub fn insert(position: usize, replacement: impl Into<String>) -> Self {
        Self {
            range: position..position,
            expected: String::new(),
            replacement: replacement.into(),
        }
    }

    /// A replacement of `range`, guarded by its current text.
    #[must_use]
    pub fn replace(
        range: Range<usize>,
        expected: impl Into<String>,
        replacement: impl Into<String>,
    ) -> Self {
        Self {
            range,
            expected: expected.into(),
            replacement: replacement.into(),
        }
    }
}

/// Bounds for a verified transaction. Exceeding any bound fails
/// validation before the document is examined.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TransactionLimits {
    /// Maximum edits in one transaction (summed across documents
    /// for a multi-document transaction).
    pub max_edits: usize,
    /// Maximum total bytes of replacement text.
    pub max_replacement_bytes: usize,
    /// Maximum total bytes of expected text.
    pub max_expected_bytes: usize,
}

impl Default for TransactionLimits {
    fn default() -> Self {
        Self {
            max_edits: 10_000,
            max_replacement_bytes: 16 * 1024 * 1024,
            max_expected_bytes: 16 * 1024 * 1024,
        }
    }
}

/// A proposed set of verified edits against one document.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VerifiedTransaction {
    /// Whole-document precondition. When present, the document's
    /// current hash must equal it or nothing is applied. When
    /// absent, each edit's expected text is the only guard; that
    /// is a deliberate, visible choice by the proposer.
    pub precondition: Option<ContentHash>,
    /// The edits, in any order, in original-document coordinates.
    pub edits: Vec<VerifiedEdit>,
    /// Bounds this proposal must fit.
    pub limits: TransactionLimits,
}

impl VerifiedTransaction {
    /// A transaction with default limits and no precondition.
    /// Add a precondition with [`VerifiedTransaction::with_precondition`]
    /// whenever the proposer read the whole document.
    #[must_use]
    pub fn new(edits: Vec<VerifiedEdit>) -> Self {
        Self {
            precondition: None,
            edits,
            limits: TransactionLimits::default(),
        }
    }

    /// The same transaction guarded by a whole-document hash.
    #[must_use]
    pub const fn with_precondition(mut self, precondition: ContentHash) -> Self {
        self.precondition = Some(precondition);
        self
    }

    /// A transaction replacing the whole document, guarded by both
    /// the hash of `current` and its exact text. This is the shape
    /// for applying a merge resolution or a formatter's output:
    /// if the document moved since `current` was read, validation
    /// fails instead of overwriting the newer text.
    #[must_use]
    pub fn whole_document(current: &str, replacement: impl Into<String>) -> Self {
        Self::new(vec![VerifiedEdit::replace(
            0..current.len(),
            current,
            replacement,
        )])
        .with_precondition(ContentHash::of_text(current))
    }

    /// Checks every edit against `table` and reports all failures
    /// together. The document is not modified.
    ///
    /// # Errors
    ///
    /// Returns [`TransactionError::Validation`] listing every
    /// failure found, or a bounds error when the proposal exceeds
    /// its limits.
    pub fn validate(&self, table: &PieceTable) -> Result<(), TransactionError> {
        let failures = self.failures(table, None);
        if failures.is_empty() {
            Ok(())
        } else {
            Err(TransactionError::Validation(failures))
        }
    }

    /// [`VerifiedTransaction::validate`], with the document
    /// hash supplied by the caller instead of computed from
    /// `table`. Validating many proposals against one document
    /// then hashes the document once, not once per proposal.
    /// The caller asserts `document_hash` is
    /// [`ContentHash::of_table`] of `table` as it stands: the
    /// precondition is checked against the supplied hash, so a
    /// hash of some other text can falsely pass or fail it.
    /// That assertion is the explicit price of the saved
    /// hashing; when it cannot be made, use
    /// [`VerifiedTransaction::validate`].
    ///
    /// # Errors
    ///
    /// Same as [`VerifiedTransaction::validate`].
    pub fn validate_with_document_hash(
        &self,
        table: &PieceTable,
        document_hash: ContentHash,
    ) -> Result<(), TransactionError> {
        let failures = self.failures(table, Some(document_hash));
        if failures.is_empty() {
            Ok(())
        } else {
            Err(TransactionError::Validation(failures))
        }
    }

    /// Validates, then applies as one undo step. Either every edit
    /// lands or none does.
    ///
    /// # Errors
    ///
    /// Returns the validation error unchanged when any edit fails;
    /// the document is then untouched, including its undo history.
    pub fn apply(&self, table: &mut PieceTable) -> Result<AppliedTransaction, TransactionError> {
        self.validate(table)?;
        let before = ContentHash::of_table(table);
        let edits = self.primitive_edits();
        table.apply_transaction(&edits);
        let after = ContentHash::of_table(table);
        Ok(AppliedTransaction {
            inverse: self.inverse(after),
            before,
            after,
            edit_count: self.edits.len(),
        })
    }

    /// The primitive edits, highest range first, so applying them
    /// sequentially never shifts the coordinates of edits still to
    /// come. Each verified edit becomes a delete of its expected
    /// text followed by an insert of its replacement at the same
    /// point; empty halves are omitted.
    fn primitive_edits(&self) -> Vec<Edit> {
        let mut ordered: Vec<&VerifiedEdit> = self.edits.iter().collect();
        ordered.sort_by(|a, b| {
            b.range
                .start
                .cmp(&a.range.start)
                .then(b.range.end.cmp(&a.range.end))
        });
        let mut edits = Vec::with_capacity(ordered.len() * 2);
        for edit in ordered {
            if !edit.expected.is_empty() {
                edits.push(Edit::Delete {
                    position: edit.range.start,
                    text: edit.expected.clone(),
                });
            }
            if !edit.replacement.is_empty() {
                edits.push(Edit::Insert {
                    position: edit.range.start,
                    text: edit.replacement.clone(),
                });
            }
        }
        edits
    }

    /// The transaction that undoes this one, in post-apply
    /// coordinates, guarded by the post-apply hash.
    fn inverse(&self, after: ContentHash) -> Self {
        /* Post-apply start of each edit shifts by the net length
         * change of every edit before it. */
        let mut ordered: Vec<&VerifiedEdit> = self.edits.iter().collect();
        ordered.sort_by(|a, b| {
            a.range
                .start
                .cmp(&b.range.start)
                .then(a.range.end.cmp(&b.range.end))
        });
        let mut shift: i128 = 0;
        let mut inverse_edits: Vec<VerifiedEdit> = Vec::with_capacity(ordered.len());
        for edit in ordered {
            let start = usize::try_from(edit.range.start as i128 + shift).unwrap_or(usize::MAX);
            let inverse = VerifiedEdit {
                range: start..start.saturating_add(edit.replacement.len()),
                expected: edit.replacement.clone(),
                replacement: edit.expected.clone(),
            };
            shift += edit.replacement.len() as i128 - edit.expected.len() as i128;
            /* Adjacent forward edits touch in post-apply
             * coordinates: two adjacent deletions become two
             * insertions at one point, which validation
             * refuses as overlapping, so the inverse could
             * never roll back. Coalesce touching inverse
             * edits into one; the expected text is contiguous
             * after the apply and the replacement restores
             * the original span whole. */
            match inverse_edits.last_mut() {
                Some(previous) if previous.range.end == inverse.range.start => {
                    previous.range.end = inverse.range.end;
                    previous.expected.push_str(&inverse.expected);
                    previous.replacement.push_str(&inverse.replacement);
                }
                _ => inverse_edits.push(inverse),
            }
        }
        Self {
            precondition: Some(after),
            edits: inverse_edits,
            /* The inverse swaps expected and replacement text,
             * so its limits swap with them: a forward transaction
             * allowed to insert far more than it expected must
             * still be able to roll back, when that inserted
             * text becomes the expected text. */
            limits: TransactionLimits {
                max_edits: self.limits.max_edits,
                max_replacement_bytes: self.limits.max_expected_bytes,
                max_expected_bytes: self.limits.max_replacement_bytes,
            },
        }
    }

    /// Every validation failure, in a deterministic order: bounds
    /// first, then the precondition, then per-edit failures by
    /// edit index, then overlaps.
    fn failures(&self, table: &PieceTable, document_hash: Option<ContentHash>) -> Vec<EditFailure> {
        let mut failures = Vec::new();
        let replacement_bytes: usize = self.edits.iter().map(|edit| edit.replacement.len()).sum();
        let expected_bytes: usize = self.edits.iter().map(|edit| edit.expected.len()).sum();
        if self.edits.len() > self.limits.max_edits
            || replacement_bytes > self.limits.max_replacement_bytes
            || expected_bytes > self.limits.max_expected_bytes
        {
            failures.push(EditFailure {
                edit: None,
                kind: FailureKind::TooLarge {
                    edits: self.edits.len(),
                    replacement_bytes,
                    expected_bytes,
                },
            });
            /* An oversized proposal is rejected whole; examining
             * its edits would only spend the resources the bound
             * exists to protect. */
            return failures;
        }
        if let Some(expected) = self.precondition {
            let actual = document_hash.unwrap_or_else(|| ContentHash::of_table(table));
            if actual != expected {
                failures.push(EditFailure {
                    edit: None,
                    kind: FailureKind::PreconditionMismatch { expected, actual },
                });
            }
        }
        for (index, edit) in self.edits.iter().enumerate() {
            if let Some(kind) = edit_failure(edit, table) {
                failures.push(EditFailure {
                    edit: Some(index),
                    kind,
                });
            }
        }
        failures.extend(overlap_failures(&self.edits));
        failures
    }
}

/// Checks one edit against the document.
fn edit_failure(edit: &VerifiedEdit, table: &PieceTable) -> Option<FailureKind> {
    if edit.expected == edit.replacement {
        return Some(FailureKind::NoOp);
    }
    if edit.range.start > edit.range.end || edit.range.end > table.len() {
        return Some(FailureKind::OutOfRange {
            range: edit.range.clone(),
            length: table.len(),
        });
    }
    if edit.range.len() != edit.expected.len() {
        return Some(FailureKind::ExpectedLengthMismatch {
            range_len: edit.range.len(),
            expected_len: edit.expected.len(),
        });
    }
    match table.text_range(edit.range.clone()) {
        Ok(actual) => {
            if actual != edit.expected {
                return Some(FailureKind::ExpectedMismatch { actual });
            }
        }
        Err(Error::InvalidUtf8) => return Some(FailureKind::NotCharBoundary),
        Err(_) => {
            return Some(FailureKind::OutOfRange {
                range: edit.range.clone(),
                length: table.len(),
            })
        }
    }
    if edit.range.is_empty() {
        /* An empty expected text matches at any point, including
         * inside a character; the insertion point itself must be
         * a character boundary. */
        if table.prepare_insert(edit.range.start, "").is_err() {
            return Some(FailureKind::NotCharBoundary);
        }
    }
    None
}

/// Overlapping edit pairs. Adjacent ranges and insertions at a
/// range boundary do not overlap; two insertions at the same point
/// do, because their relative order would be ambiguous.
fn overlap_failures(edits: &[VerifiedEdit]) -> Vec<EditFailure> {
    let mut ordered: Vec<usize> = (0..edits.len()).collect();
    ordered.sort_by(|&a, &b| {
        edits[a]
            .range
            .start
            .cmp(&edits[b].range.start)
            .then(edits[a].range.end.cmp(&edits[b].range.end))
            .then(a.cmp(&b))
    });
    /* Sweep in start order, remembering the non-empty range that
     * reaches furthest and the most recent insertion point. Any
     * overlap involves one of those two: an earlier range ending
     * sooner cannot contain a point the furthest range misses. */
    let mut failures = Vec::new();
    let mut furthest: Option<usize> = None;
    let mut last_insert: Option<usize> = None;
    for index in ordered {
        let range = &edits[index].range;
        let mut overlapped = None;
        if range.is_empty() {
            if let Some(other) = furthest {
                let outer = &edits[other].range;
                if (outer.start..outer.end).contains(&range.start) {
                    overlapped = Some(other);
                }
            }
            if overlapped.is_none() {
                if let Some(other) = last_insert {
                    if edits[other].range.start == range.start {
                        overlapped = Some(other);
                    }
                }
            }
            last_insert = Some(index);
        } else {
            if let Some(other) = furthest {
                if range.start < edits[other].range.end {
                    overlapped = Some(other);
                }
            }
            if overlapped.is_none() {
                if let Some(other) = last_insert {
                    let point = edits[other].range.start;
                    if range.start < point && point < range.end {
                        overlapped = Some(other);
                    }
                }
            }
            if furthest.is_none_or(|other| range.end > edits[other].range.end) {
                furthest = Some(index);
            }
        }
        if let Some(other) = overlapped {
            failures.push(EditFailure {
                edit: Some(index),
                kind: FailureKind::Overlaps { other },
            });
        }
    }
    failures
}

/// One validation failure. `edit` is the index into the proposed
/// edit list, or `None` for whole-transaction failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EditFailure {
    /// Index of the failing edit, when the failure is per-edit.
    pub edit: Option<usize>,
    /// What failed.
    pub kind: FailureKind,
}

/// Why one edit, or the whole transaction, failed validation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FailureKind {
    /// The proposal exceeds its [`TransactionLimits`].
    TooLarge {
        /// Edits proposed.
        edits: usize,
        /// Total replacement bytes proposed.
        replacement_bytes: usize,
        /// Total expected bytes proposed.
        expected_bytes: usize,
    },
    /// The document hash differs from the precondition: the
    /// document changed since the proposer read it.
    PreconditionMismatch {
        /// Hash the proposer expected.
        expected: ContentHash,
        /// Hash of the document as it stands.
        actual: ContentHash,
    },
    /// Expected and replacement text are identical. A no-op edit
    /// is rejected rather than silently accepted, so a proposer
    /// bug cannot hide inside a successful transaction.
    NoOp,
    /// The range is inverted or past the end of the document.
    OutOfRange {
        /// The proposed range.
        range: Range<usize>,
        /// Document length in bytes.
        length: usize,
    },
    /// The expected text length differs from the range length.
    ExpectedLengthMismatch {
        /// Bytes in the proposed range.
        range_len: usize,
        /// Bytes in the expected text.
        expected_len: usize,
    },
    /// The document text in the range is not the expected text.
    ExpectedMismatch {
        /// Text actually present. Bounded by the expected-text
        /// limit, since the range length equals it here. The
        /// [`fmt::Display`] rendering shows only a bounded
        /// preview of it; this field keeps the whole text.
        actual: String,
    },
    /// The range or insertion point splits a UTF-8 character.
    NotCharBoundary,
    /// This edit overlaps edit `other`; coordinates would be
    /// ambiguous.
    Overlaps {
        /// Index of the edit it overlaps.
        other: usize,
    },
}

/// Why a verified transaction could not be applied or rolled back.
#[derive(Debug)]
pub enum TransactionError {
    /// Validation found failures; nothing was applied.
    Validation(Vec<EditFailure>),
    /// Multi-document validation found failures, attributed to
    /// their documents; nothing was applied to any document.
    MultiValidation(Vec<DocumentFailure>),
    /// A hash string was not a 64-character hex digest.
    InvalidHash,
    /// A multi-document plan named the same document twice, or the
    /// supplied targets did.
    DuplicateDocument(String),
    /// A multi-document plan named a document that was not among
    /// the supplied targets.
    MissingDocument(String),
    /// The underlying document operation failed, for example a
    /// journal write. For a multi-document transaction this is
    /// reported only after compensating rollback of the documents
    /// already applied; see
    /// [`TransactionError::RollbackFailed`] for the worse case.
    Document(Error),
    /// Applying failed partway and rolling back at least one
    /// already-applied document also failed. Every
    /// already-applied document is attempted even when an
    /// earlier rollback fails, so one bad rollback does not
    /// strand the rest in their applied state. The named
    /// documents may hold the applied state.
    RollbackFailed {
        /// First document whose rollback failed.
        document: String,
        /// Why applying stopped.
        apply_error: String,
        /// Why each failed rollback failed, one
        /// `document: error` entry per failure, in the order
        /// the rollbacks were attempted.
        rollback_error: String,
    },
}

impl fmt::Display for TransactionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MultiValidation(failures) => {
                write!(f, "multi-document validation failed: ")?;
                for (index, attributed) in failures.iter().enumerate() {
                    if index > 0 {
                        write!(f, "; ")?;
                    }
                    write!(f, "{:?}: {}", attributed.id, attributed.failure.kind)?;
                }
                Ok(())
            }
            Self::Validation(failures) => {
                write!(f, "transaction validation failed: ")?;
                for (index, failure) in failures.iter().enumerate() {
                    if index > 0 {
                        write!(f, "; ")?;
                    }
                    match failure.edit {
                        Some(edit) => write!(f, "edit {edit}: ")?,
                        None => write!(f, "transaction: ")?,
                    }
                    write!(f, "{}", failure.kind)?;
                }
                Ok(())
            }
            Self::InvalidHash => write!(f, "hash is not a 64-character hex digest"),
            Self::DuplicateDocument(id) => write!(f, "document {id:?} named more than once"),
            Self::MissingDocument(id) => write!(f, "document {id:?} was not supplied"),
            Self::Document(error) => write!(f, "document error: {error}"),
            Self::RollbackFailed {
                apply_error,
                rollback_error,
                ..
            } => write!(
                f,
                "apply failed ({apply_error}) and rollback failed: {rollback_error}"
            ),
        }
    }
}

impl fmt::Display for FailureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge {
                edits,
                replacement_bytes,
                expected_bytes,
            } => write!(
                f,
                "proposal too large: {edits} edits, {replacement_bytes} replacement bytes, {expected_bytes} expected bytes"
            ),
            Self::PreconditionMismatch { expected, actual } => {
                write!(f, "precondition hash {expected} does not match document hash {actual}")
            }
            Self::NoOp => write!(f, "expected and replacement text are identical"),
            Self::OutOfRange { range, length } => write!(
                f,
                "range {}..{} is outside document of {length} bytes",
                range.start, range.end
            ),
            Self::ExpectedLengthMismatch {
                range_len,
                expected_len,
            } => write!(
                f,
                "range is {range_len} bytes but expected text is {expected_len} bytes"
            ),
            Self::ExpectedMismatch { actual } => {
                /* The actual text can be as large as the
                 * expected-text limit (16 MiB by default), and
                 * debug-escaping can multiply that. An error
                 * message gets a bounded preview plus the true
                 * length; the full text stays in the field. */
                const PREVIEW_BYTES: usize = 80;
                if actual.len() <= PREVIEW_BYTES {
                    write!(f, "expected text does not match document text {actual:?}")
                } else {
                    let mut end = PREVIEW_BYTES;
                    while !actual.is_char_boundary(end) {
                        end -= 1;
                    }
                    write!(
                        f,
                        "expected text does not match document text {:?} \
                         (first {end} of {} bytes)",
                        &actual[..end],
                        actual.len()
                    )
                }
            }
            Self::NotCharBoundary => write!(f, "range splits a UTF-8 character"),
            Self::Overlaps { other } => write!(f, "overlaps edit {other}"),
        }
    }
}

impl std::error::Error for TransactionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Document(error) => Some(error),
            _ => None,
        }
    }
}

/// Proof of an applied transaction, carrying its verified inverse.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedTransaction {
    inverse: VerifiedTransaction,
    before: ContentHash,
    after: ContentHash,
    edit_count: usize,
}

impl AppliedTransaction {
    /// Document hash before the transaction.
    #[must_use]
    pub const fn before(&self) -> ContentHash {
        self.before
    }

    /// Document hash after the transaction.
    #[must_use]
    pub const fn after(&self) -> ContentHash {
        self.after
    }

    /// Edits that were applied.
    #[must_use]
    pub const fn edit_count(&self) -> usize {
        self.edit_count
    }

    /// The verified inverse transaction, in post-apply coordinates
    /// and guarded by the post-apply hash. Applying it is the
    /// rollback; it is exposed so callers can journal or inspect
    /// it through the same path as any proposal. Its expected
    /// and replacement limits are the forward transaction's,
    /// swapped, matching the swapped texts.
    #[must_use]
    pub const fn inverse(&self) -> &VerifiedTransaction {
        &self.inverse
    }

    /// Rolls the document back to its pre-transaction text. The
    /// inverse is verified like any proposal: if the document has
    /// changed since the transaction applied, rollback fails and
    /// changes nothing, rather than overwriting the newer edits.
    /// The rollback itself is one undo step.
    ///
    /// # Errors
    ///
    /// Returns the validation error when the document no longer
    /// matches the applied state.
    pub fn rollback(&self, table: &mut PieceTable) -> Result<Self, TransactionError> {
        self.inverse.apply(table)
    }
}

impl Document {
    /// Validates and applies a verified transaction as one
    /// journaled undo step. Validation runs before journaling, so
    /// a rejected proposal leaves neither text nor journal traces.
    ///
    /// # Errors
    ///
    /// Returns [`TransactionError::Validation`] when any edit
    /// fails, or [`TransactionError::Document`] when journaling
    /// fails; in both cases the document text is unchanged.
    pub fn apply_verified(
        &mut self,
        transaction: &VerifiedTransaction,
    ) -> Result<AppliedTransaction, TransactionError> {
        transaction.validate(self.table())?;
        let before = ContentHash::of_table(self.table());
        let edits = transaction.primitive_edits();
        self.apply_transaction(&edits)
            .map_err(TransactionError::Document)?;
        let after = ContentHash::of_table(self.table());
        Ok(AppliedTransaction {
            inverse: transaction.inverse(after),
            before,
            after,
            edit_count: transaction.edits.len(),
        })
    }

    /// Rolls back a transaction previously applied to this
    /// document, journaled like any other edit. Refuses, changing
    /// nothing, when the document has moved on since.
    ///
    /// # Errors
    ///
    /// Returns the validation error when the document no longer
    /// matches the applied state.
    pub fn rollback_verified(
        &mut self,
        applied: &AppliedTransaction,
    ) -> Result<AppliedTransaction, TransactionError> {
        self.apply_verified(applied.inverse())
    }
}

/// One document's part of a [`MultiDocumentTransaction`]. The `id`
/// is the caller's name for the document (a path, a buffer id);
/// core treats it as an opaque key matched against supplied
/// targets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentPlan {
    /// Caller-chosen document identifier.
    pub id: String,
    /// Verified edits for that document.
    pub transaction: VerifiedTransaction,
}

/// A verified transaction spanning several documents.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MultiDocumentTransaction {
    /// One plan per document. Naming a document twice is an error.
    pub plans: Vec<DocumentPlan>,
    /// Bounds summed across all plans.
    pub limits: TransactionLimits,
}

/// One validation failure attributed to its document.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DocumentFailure {
    /// The document identifier from the plan.
    pub id: String,
    /// The failure within that document's plan.
    pub failure: EditFailure,
}

/// Per-document outcome of an applied multi-document transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedDocument {
    /// The document identifier from the plan.
    pub id: String,
    /// Its applied transaction, with verified inverse.
    pub applied: AppliedTransaction,
}

impl MultiDocumentTransaction {
    /// A multi-document transaction with default total limits.
    #[must_use]
    pub fn new(plans: Vec<DocumentPlan>) -> Self {
        Self {
            plans,
            limits: TransactionLimits::default(),
        }
    }

    /// Validates every plan against its target, then applies all.
    /// Targets are `(id, document)` pairs; extra targets are
    /// ignored, a planned document missing from the targets fails
    /// validation, and duplicate ids on either side are errors.
    ///
    /// If applying fails partway (a journal write, in practice),
    /// documents already applied are rolled back through their
    /// verified inverses, newest first, before the error returns.
    /// A rollback that itself fails does not stop the remaining
    /// rollbacks; every already-applied document is attempted.
    ///
    /// # Errors
    ///
    /// Returns [`TransactionError::MultiValidation`] with failures
    /// from every document, each attributed to its document id.
    /// Returns
    /// [`TransactionError::RollbackFailed`] only when a
    /// compensating rollback itself fails.
    pub fn apply(
        &self,
        targets: &mut [(&str, &mut Document)],
    ) -> Result<Vec<AppliedDocument>, TransactionError> {
        let mut planned = BTreeSet::new();
        for plan in &self.plans {
            if !planned.insert(plan.id.as_str()) {
                return Err(TransactionError::DuplicateDocument(plan.id.clone()));
            }
        }
        /* One index over the targets, built once: resolving
         * each plan by scanning the target list made the whole
         * transaction quadratic in the number of documents,
         * and the compensating rollback repeated the scan per
         * applied document. */
        let mut target_index: HashMap<&str, usize> = HashMap::with_capacity(targets.len());
        for (index, (id, _)) in targets.iter().enumerate() {
            if target_index.insert(*id, index).is_some() {
                return Err(TransactionError::DuplicateDocument((*id).to_owned()));
            }
        }
        let total_edits: usize = self
            .plans
            .iter()
            .map(|plan| plan.transaction.edits.len())
            .sum();
        let total_replacement: usize = self
            .plans
            .iter()
            .flat_map(|plan| &plan.transaction.edits)
            .map(|edit| edit.replacement.len())
            .sum();
        let total_expected: usize = self
            .plans
            .iter()
            .flat_map(|plan| &plan.transaction.edits)
            .map(|edit| edit.expected.len())
            .sum();
        if total_edits > self.limits.max_edits
            || total_replacement > self.limits.max_replacement_bytes
            || total_expected > self.limits.max_expected_bytes
        {
            return Err(TransactionError::Validation(vec![EditFailure {
                edit: None,
                kind: FailureKind::TooLarge {
                    edits: total_edits,
                    replacement_bytes: total_replacement,
                    expected_bytes: total_expected,
                },
            }]));
        }

        /* Resolve and validate everything before touching any
         * document. Indices into targets, in plan order. */
        let mut resolved: Vec<usize> = Vec::with_capacity(self.plans.len());
        let mut failures = Vec::new();
        for plan in &self.plans {
            let Some(&index) = target_index.get(plan.id.as_str()) else {
                return Err(TransactionError::MissingDocument(plan.id.clone()));
            };
            if let Err(TransactionError::Validation(plan_failures)) =
                plan.transaction.validate(targets[index].1.table())
            {
                failures.extend(plan_failures.into_iter().map(|failure| DocumentFailure {
                    id: plan.id.clone(),
                    failure,
                }));
            }
            resolved.push(index);
        }
        if !failures.is_empty() {
            return Err(TransactionError::MultiValidation(failures));
        }

        let mut applied: Vec<AppliedDocument> = Vec::with_capacity(self.plans.len());
        for (plan, &index) in self.plans.iter().zip(&resolved) {
            match targets[index].1.apply_verified(&plan.transaction) {
                Ok(done) => applied.push(AppliedDocument {
                    id: plan.id.clone(),
                    applied: done,
                }),
                Err(error) => {
                    let apply_error = error.to_string();
                    let failures = rollback_applied(&applied, |done| {
                        let Some(&index) = target_index.get(done.id.as_str()) else {
                            return Err("target document no longer supplied".to_owned());
                        };
                        targets[index]
                            .1
                            .rollback_verified(&done.applied)
                            .map(|_| ())
                            .map_err(|rollback_error| rollback_error.to_string())
                    });
                    if let Some((document, _)) = failures.first() {
                        return Err(TransactionError::RollbackFailed {
                            document: document.clone(),
                            apply_error,
                            rollback_error: failures
                                .iter()
                                .map(|(id, message)| format!("{id:?}: {message}"))
                                .collect::<Vec<_>>()
                                .join("; "),
                        });
                    }
                    return Err(error);
                }
            }
        }
        Ok(applied)
    }
}

/// Compensating rollback of already-applied documents, newest
/// first. Every document is attempted: a failure is recorded
/// and the remaining rollbacks still run, because stopping at
/// the first failure would strand every earlier document in
/// its applied state for no reason. Returns one
/// `(document, error)` pair per failed rollback, in attempt
/// order; empty when every rollback succeeded.
///
/// Split from [`MultiDocumentTransaction::apply`] so the
/// continue-on-failure contract is testable without inducing
/// a journal failure in a real document.
fn rollback_applied(
    applied: &[AppliedDocument],
    mut rollback: impl FnMut(&AppliedDocument) -> Result<(), String>,
) -> Vec<(String, String)> {
    let mut failures = Vec::new();
    for done in applied.iter().rev() {
        if let Err(error) = rollback(done) {
            failures.push((done.id.clone(), error));
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::{
        rollback_applied, AppliedDocument, AppliedTransaction, ContentHash, VerifiedTransaction,
    };
    use std::cell::RefCell;

    fn applied_document(id: &str) -> AppliedDocument {
        AppliedDocument {
            id: id.to_owned(),
            applied: AppliedTransaction {
                inverse: VerifiedTransaction::default(),
                before: ContentHash::of_text(""),
                after: ContentHash::of_text(""),
                edit_count: 0,
            },
        }
    }

    #[test]
    fn rollback_continues_past_a_failed_document() {
        let applied = vec![
            applied_document("first"),
            applied_document("second"),
            applied_document("third"),
        ];
        let attempted = RefCell::new(Vec::new());
        /* Newest first: "third" rolls back, "second" fails, and
         * "first" must still be attempted afterwards. */
        let failures = rollback_applied(&applied, |done| {
            attempted.borrow_mut().push(done.id.clone());
            if done.id == "second" {
                Err("journal write failed".to_owned())
            } else {
                Ok(())
            }
        });
        assert_eq!(attempted.into_inner(), ["third", "second", "first"]);
        assert_eq!(
            failures,
            [("second".to_owned(), "journal write failed".to_owned())]
        );
    }

    #[test]
    fn rollback_reports_every_failure_in_attempt_order() {
        let applied = vec![applied_document("first"), applied_document("second")];
        let failures = rollback_applied(&applied, |done| Err(format!("{} is stuck", done.id)));
        assert_eq!(
            failures,
            [
                ("second".to_owned(), "second is stuck".to_owned()),
                ("first".to_owned(), "first is stuck".to_owned()),
            ]
        );
        assert_eq!(
            rollback_applied(&applied, |_| Ok(())),
            Vec::<(String, String)>::new()
        );
        assert_eq!(
            rollback_applied(&[], |_| Ok(())),
            Vec::<(String, String)>::new()
        );
    }
}
