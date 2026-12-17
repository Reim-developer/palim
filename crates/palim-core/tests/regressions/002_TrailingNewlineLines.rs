//! Regression 002: line indexing must match the editor convention
//! the frontend and preview backend use. A trailing newline adds a
//! final empty line, an empty document is one empty line, and no
//! line text includes its newline. Before the fix, "a\n" reported
//! one line whose text was "a\n", and "" reported zero lines.

use palim_core::PieceTable;

#[test]
fn trailing_newline_adds_a_final_empty_line() {
    let mut table = PieceTable::from_text("a\nb\n");
    assert_eq!(table.line_count(), 3);
    assert_eq!(table.line_text(0).unwrap().as_deref(), Some("a"));
    assert_eq!(table.line_text(1).unwrap().as_deref(), Some("b"));
    assert_eq!(table.line_text(2).unwrap().as_deref(), Some(""));
    assert_eq!(table.line_range(2), Some(4..4));
}

#[test]
fn empty_document_is_one_empty_line() {
    let mut table = PieceTable::from_text("");
    assert_eq!(table.line_count(), 1);
    assert_eq!(table.line_text(0).unwrap().as_deref(), Some(""));
    assert_eq!(table.line_text(1).unwrap(), None);
}

#[test]
fn no_trailing_newline_keeps_the_last_line() {
    let mut table = PieceTable::from_text("a\nb");
    assert_eq!(table.line_count(), 2);
    assert_eq!(table.line_text(1).unwrap().as_deref(), Some("b"));
}
