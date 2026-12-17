//! Regression 005: renaming a file with unsaved edits (file and
//! journal moved together, document rebound) keeps the edits
//! dirty in memory and recoverable after a crash.

use std::fs;

use palim_core::Document;

#[test]
fn rename_keeps_dirty_state_and_recovery() {
    let directory =
        std::env::temp_dir().join(format!("palim-regression-005-{}", std::process::id()));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let old = directory.join("old.txt");
    let new = directory.join("new.txt");
    fs::write(&old, "hello").unwrap();
    {
        let mut document = Document::open(&old).unwrap();
        document.insert(5, " world").unwrap();
        assert!(document.is_dirty());
        fs::rename(&old, &new).unwrap();
        fs::rename(
            directory.join("old.txt.palim-journal"),
            directory.join("new.txt.palim-journal"),
        )
        .unwrap();
        document.rebind_path(&new).unwrap();
        assert_eq!(document.path(), Some(new.as_path()));
        assert!(document.is_dirty());
        assert_eq!(document.table().text().unwrap(), "hello world");
        /* Crash: drop without saving. */
    }
    let mut document = Document::open(&new).unwrap();
    assert_eq!(document.table().text().unwrap(), "hello world");
    assert!(document.is_dirty());
    assert!(document.recovery().transactions > 0);
    let _ = fs::remove_dir_all(&directory);
}
