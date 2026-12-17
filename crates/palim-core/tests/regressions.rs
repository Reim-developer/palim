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
