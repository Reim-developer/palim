//! Regression 003: a byte-order mark before `BEGIN` read as
//! punctuation to the first-keyword scan, so
//! `"\u{feff}BEGIN IMMEDIATE"` ran as a write statement,
//! opened a transaction the session did not know about, and
//! later writes were silently rolled back on close. The
//! lexer now treats BOMs as trivia, classifies reads and
//! writes by their whole token stream, and lets a
//! `CREATE TRIGGER` body hold its semicolons without
//! smuggling a second statement past its `END`.

use std::path::PathBuf;

use palim_db::{check_read_statement, check_write_statement, Writable};

fn fixture(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("palim-db-regression-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("fixture.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT); \
             INSERT INTO notes VALUES (1, 'one');",
        )
        .unwrap();
    drop(connection);
    path
}

#[test]
fn bom_cannot_smuggle_transaction_control() {
    let path = fixture("bom");
    let mut session = Writable::open(&path).unwrap();
    for sql in [
        "\u{feff}BEGIN IMMEDIATE",
        "\u{feff}\u{feff}BEGIN IMMEDIATE",
        "/* /* */ x */ BEGIN",
        "EXPLAIN INSERT INTO notes VALUES (2, 'two')",
        "REINDEX",
        "SELECT * FROM notes",
    ] {
        assert!(session.execute(sql, &[]).is_err(), "accepted: {sql:?}");
        assert!(!session.in_transaction(), "transaction opened by {sql:?}");
    }
    /* The write after the refused BEGINs is durable: no
     * hidden transaction is holding it for rollback. */
    session
        .execute("INSERT INTO notes VALUES (2, 'two')", &[])
        .unwrap();
    drop(session);
    let connection = rusqlite::Connection::open(&path).unwrap();
    let count: i64 = connection
        .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 2);
}

#[test]
fn trigger_bodies_hold_semicolons_but_nothing_more() {
    let path = fixture("trigger");
    let mut session = Writable::open(&path).unwrap();
    session
        .execute(
            "CREATE TRIGGER notes_log AFTER INSERT ON notes BEGIN \
             UPDATE notes SET body = body; SELECT 1; END",
            &[],
        )
        .unwrap();
    assert!(session
        .execute(
            "CREATE TRIGGER evil AFTER INSERT ON notes BEGIN \
             SELECT 1; END; DELETE FROM notes",
            &[],
        )
        .is_err());
    let page = session
        .query_page("SELECT count(*) FROM notes", &[], 0, 10)
        .unwrap();
    assert_eq!(page.rows.len(), 1);
}

#[test]
fn read_and_write_classification_is_explicit() {
    for sql in [
        "SET default_transaction_read_only = off",
        "SELECT set_config('statement_timeout', '0', false)",
        "WITH x AS (DELETE FROM notes RETURNING *) SELECT * FROM x",
    ] {
        assert!(check_read_statement(sql).is_err(), "read accepted: {sql}");
    }
    for sql in ["SELECT 1", "SHOW server_version", "SET x = 1"] {
        assert!(check_write_statement(sql).is_err(), "write accepted: {sql}");
    }
}
