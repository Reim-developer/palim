//! Aggregated regression tests, one file per case under
//! `tests/regressions/`.

#[path = "regressions/001_TornJournalTail.rs"]
mod torn_journal_tail;

#[path = "regressions/002_TrailingNewlineLines.rs"]
mod trailing_newline_lines;
