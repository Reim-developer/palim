//! Regression 009: two adjacent deletions applied cleanly
//! but could not roll back. Their inverse edits are two
//! insertions at the same point, which validation refuses
//! as overlapping. Touching inverse edits now coalesce
//! into one edit over the contiguous post-apply span.

use palim_core::{Document, VerifiedEdit, VerifiedTransaction};

#[test]
fn adjacent_deletions_apply_and_roll_back() {
    let mut document = Document::untitled();
    document.insert(0, "abcdef").unwrap();
    let transaction = VerifiedTransaction::new(vec![
        VerifiedEdit::replace(1..2, "b", ""),
        VerifiedEdit::replace(2..3, "c", ""),
        VerifiedEdit::replace(4..5, "e", ""),
    ]);
    let applied = document.apply_verified(&transaction).unwrap();
    assert_eq!(document.table().text().unwrap(), "adf");
    let rolled_back = document.rollback_verified(&applied).unwrap();
    assert_eq!(document.table().text().unwrap(), "abcdef");
    /* The rollback record re-applies the deletions. */
    document.rollback_verified(&rolled_back).unwrap();
    assert_eq!(document.table().text().unwrap(), "adf");
}

#[test]
fn adjacent_replacements_roll_back() {
    let mut document = Document::untitled();
    document.insert(0, "abcdef").unwrap();
    let transaction = VerifiedTransaction::new(vec![
        VerifiedEdit::replace(0..2, "ab", "x"),
        VerifiedEdit::replace(2..4, "cd", ""),
        VerifiedEdit::replace(4..6, "ef", "yz"),
    ]);
    let applied = document.apply_verified(&transaction).unwrap();
    assert_eq!(document.table().text().unwrap(), "xyz");
    document.rollback_verified(&applied).unwrap();
    assert_eq!(document.table().text().unwrap(), "abcdef");
}
