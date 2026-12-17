//! Regression 004: a journal written against different file
//! content (external change between sessions) must not replay
//! onto the new content and corrupt it.

use std::fs;

use palim_core::Document;

#[test]
fn journal_for_changed_file_is_not_replayed() {
    let directory =
        std::env::temp_dir().join(format!("palim-regression-004-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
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
