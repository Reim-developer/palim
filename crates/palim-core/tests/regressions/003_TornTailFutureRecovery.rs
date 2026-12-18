//! Regression 003: edits journaled after a torn tail was ignored
//! must still recover. Appending after the torn bytes made every
//! later transaction unreachable, while the UI said "journaled".

use std::fs::{self, OpenOptions};
use std::io::Write;

use palim_core::Document;

#[test]
fn edits_after_torn_tail_still_recover() {
    let _temp_guard_5 = tempfile::tempdir().unwrap();
    let directory = _temp_guard_5.path().to_path_buf();
    let path = directory.join("note.txt");
    fs::write(&path, "base").unwrap();
    {
        let mut document = Document::open(&path).unwrap();
        document.insert(4, "+kept").unwrap();
    }
    let mut journal = OpenOptions::new()
        .append(true)
        .open(Document::journal_path_for(&path))
        .unwrap();
    journal.write_all(&[64, 0, 0, 0, 1, 2]).unwrap();
    drop(journal);

    {
        let mut document = Document::open(&path).unwrap();
        assert!(document.recovery().torn_tail);
        let end = document.len();
        document.insert(end, "+later").unwrap();
    }
    let mut document = Document::open(&path).unwrap();
    assert_eq!(document.table().text().unwrap(), "base+kept+later");
}
