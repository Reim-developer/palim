//! Regression 002: the authorizer allowed every allowlisted
//! pragma by name alone, so the setter form slipped through:
//! `PRAGMA encoding = 'UTF-16le'` ran on a read-only viewer.
//! A value is now accepted only for pragmas whose argument
//! names what to inspect; the rest are read-only bare.

use std::path::PathBuf;

use palim_db::Viewer;

fn fixture(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("palim-db-regression-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("fixture.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);")
        .unwrap();
    drop(connection);
    path
}

#[test]
fn pragma_setter_form_is_denied() {
    let path = fixture("pragma");
    let before = std::fs::read(&path).unwrap();
    let viewer = Viewer::open(&path).unwrap();
    for sql in [
        "PRAGMA encoding = 'UTF-16le'",
        "PRAGMA encoding('UTF-16le')",
        "PRAGMA database_list = 'x'",
        "PRAGMA compile_options = 'x'",
        "PRAGMA function_list('x')",
        "PRAGMA pragma_list = 'x'",
    ] {
        assert!(
            viewer.query_page(sql, &[], 0, 10).is_err(),
            "accepted: {sql}"
        );
    }
    // Bare reads and inspection arguments still work.
    for sql in [
        "PRAGMA encoding",
        "PRAGMA database_list",
        "PRAGMA table_info(notes)",
        "PRAGMA table_info = notes",
        "PRAGMA index_list(notes)",
        "PRAGMA foreign_key_check(notes)",
        "PRAGMA integrity_check(10)",
        "PRAGMA table_list(main)",
    ] {
        assert!(
            viewer.query_page(sql, &[], 0, 10).is_ok(),
            "rejected: {sql}"
        );
    }
    drop(viewer);
    assert_eq!(std::fs::read(&path).unwrap(), before, "file changed");
}
