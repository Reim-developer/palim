//! Regression 001: a torn journal tail (crash mid-append) must not
//! lose the valid transactions before it, and must not be applied.

use std::fs::{self, OpenOptions};
use std::io::Write;

use palim_core::Document;

#[test]
fn torn_journal_tail_keeps_valid_edits() {
    let _temp_guard_4 = tempfile::tempdir().unwrap();
    let directory = _temp_guard_4.path().to_path_buf();
    let path = directory.join("note.txt");
    fs::write(&path, "base").unwrap();
    {
        let mut document = Document::open(&path).unwrap();
        document.insert(4, "+kept").unwrap();
    }
    // Simulate a crash halfway through appending the next record.
    let mut journal = OpenOptions::new()
        .append(true)
        .open(Document::journal_path_for(&path))
        .unwrap();
    journal.write_all(&[64, 0, 0, 0, 1, 2]).unwrap();
    drop(journal);

    let mut document = Document::open(&path).unwrap();
    assert!(document.recovery().torn_tail);
    assert_eq!(document.table().text().unwrap(), "base+kept");
}
