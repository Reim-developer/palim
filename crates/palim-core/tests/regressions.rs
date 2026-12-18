//! Aggregated regression tests, one file per case under
//! `tests/regressions/`.

#[path = "regressions/001_TornJournalTail.rs"]
mod torn_journal_tail;

#[path = "regressions/002_TrailingNewlineLines.rs"]
mod trailing_newline_lines;

#[path = "regressions/003_TornTailFutureRecovery.rs"]
mod torn_tail_future_recovery;

#[path = "regressions/004_JournalBaseConflict.rs"]
mod journal_base_conflict;
#[path = "regressions/005_RenameKeepsJournal.rs"]
mod rename_keeps_journal;

#[path = "regressions/006_AsymmetricRollbackLimits.rs"]
mod asymmetric_rollback_limits;

#[path = "regressions/007_ExpectedMismatchDisplayCap.rs"]
mod expected_mismatch_display_cap;

#[path = "regressions/008_MergeLimitsBeforeSplit.rs"]
mod merge_limits_before_split;

#[path = "regressions/009_AdjacentDeletionRollback.rs"]
mod adjacent_deletion_rollback;

#[path = "regressions/010_MergeDiffBounds.rs"]
mod merge_diff_bounds;

#[path = "regressions/011_JournalStreamingReplay.rs"]
mod journal_streaming_replay;

#[path = "regressions/012_MultiDocumentResolution.rs"]
mod multi_document_resolution;
