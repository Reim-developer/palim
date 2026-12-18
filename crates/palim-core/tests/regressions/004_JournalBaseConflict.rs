//! Regression 004: a journal written against different file
//! content (external change between sessions) must not replay
//! onto the new content and corrupt it.

use std::fs;

use palim_core::Document;

#[test]
fn journal_for_changed_file_is_not_replayed() {
    let _temp_guard_6 = tempfile::tempdir().unwrap();
    let directory = _temp_guard_6.path().to_path_buf();
    let path = directory.join("note.txt");
    fs::write(&path, "original").unwrap();
    {
        let mut document = Document::open(&path).unwrap();
        document.insert(8, " edited").unwrap();
    }
    // The file changes externally before the next open.
    fs::write(&path, "replaced externally").unwrap();

    let mut document = Document::open(&path).unwrap();
    assert!(document.recovery().conflict);
    assert_eq!(document.recovery().transactions, 0);
    assert_eq!(document.table().text().unwrap(), "replaced externally");
    assert!(!document.is_dirty());
}
