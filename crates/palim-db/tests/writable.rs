//! Write sessions against a real database file: explicit
//! transactions, refused statement classes, and the viewer
//! staying read-only beside a writer.

use std::path::PathBuf;

use palim_db::{DbError, Param, Viewer, Writable};

fn fixture(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("palim-db-write-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("fixture.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             INSERT INTO notes VALUES (1, 'first');",
        )
        .unwrap();
    drop(connection);
    path
}

fn bodies(session: &Writable) -> Vec<String> {
    session
        .query_page("SELECT body FROM notes ORDER BY id", &[], 0, 100)
        .unwrap()
        .rows
        .iter()
        .map(|row| match &row[0] {
            palim_db::Cell::Text { value, .. } => value.clone(),
            other => panic!("expected text, got {other:?}"),
        })
        .collect()
}

#[test]
fn autocommit_write_is_durable_and_reported() {
    let path = fixture("autocommit");
    let mut session = Writable::open(&path).unwrap();
    let outcome = session
        .execute(
            "INSERT INTO notes (body) VALUES (?1)",
            &[Param::Text {
                value: "second".to_owned(),
            }],
        )
        .unwrap();
    assert_eq!(outcome.rows_affected, 1);
    assert_eq!(outcome.last_insert_rowid, 2);
    assert!(!outcome.in_transaction);
    drop(session);
    let viewer = Viewer::open(&path).unwrap();
    assert_eq!(viewer.table_page("notes", 0, 10).unwrap().rows.len(), 2);
}

#[test]
fn explicit_transaction_commits_and_rolls_back() {
    let path = fixture("transaction");
    let mut session = Writable::open(&path).unwrap();
    assert!(matches!(
        session.commit(),
        Err(DbError::StatementRejected(_))
    ));
    session.begin().unwrap();
    assert!(session.in_transaction());
    assert!(session.begin().is_err());
    session
        .execute("INSERT INTO notes (body) VALUES ('kept')", &[])
        .unwrap();
    assert_eq!(bodies(&session), ["first", "kept"]);
    session.rollback().unwrap();
    assert_eq!(bodies(&session), ["first"]);

    session.begin().unwrap();
    session
        .execute("UPDATE notes SET body = 'changed' WHERE id = 1", &[])
        .unwrap();
    session.commit().unwrap();
    assert_eq!(bodies(&session), ["changed"]);
}

#[test]
fn dropping_an_open_transaction_rolls_it_back() {
    let path = fixture("drop");
    {
        let mut session = Writable::open(&path).unwrap();
        session.begin().unwrap();
        session
            .execute("INSERT INTO notes (body) VALUES ('lost')", &[])
            .unwrap();
    }
    let session = Writable::open(&path).unwrap();
    assert_eq!(bodies(&session), ["first"]);
}

#[test]
fn refused_statement_classes_never_run() {
    let path = fixture("refused");
    let mut session = Writable::open(&path).unwrap();
    for sql in [
        "BEGIN",
        "/* comment */ COMMIT",
        "-- note\nROLLBACK",
        "SAVEPOINT x",
        "ATTACH 'other.db' AS other",
        "DETACH other",
        "VACUUM",
        "PRAGMA journal_mode = WAL",
        "PRAGMA writable_schema = ON",
        "SELECT body FROM notes",
        "INSERT INTO notes (body) VALUES ('a'); DELETE FROM notes",
        "CREATE VIRTUAL TABLE t USING fts5(body)",
        "INSERT INTO notes (body) VALUES (load_extension('x'))",
    ] {
        assert!(session.execute(sql, &[]).is_err(), "{sql}");
    }
    assert_eq!(bodies(&session), ["first"]);
    assert!(!session.in_transaction());
}

#[test]
fn schema_writes_and_returning_work() {
    let path = fixture("schema");
    let mut session = Writable::open(&path).unwrap();
    session
        .execute("CREATE TABLE tags (name TEXT PRIMARY KEY)", &[])
        .unwrap();
    let outcome = session
        .execute("INSERT INTO notes (body) VALUES ('x') RETURNING id", &[])
        .unwrap();
    assert_eq!(outcome.rows_affected, 1);
    assert!(session
        .schema()
        .unwrap()
        .tables
        .iter()
        .any(|table| table.name == "tags"));
    session.execute("DROP TABLE tags", &[]).unwrap();
}

#[test]
fn write_open_never_creates_a_file() {
    let directory =
        std::env::temp_dir().join(format!("palim-db-write-{}-missing", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("missing.db");
    assert!(Writable::open(&path).is_err());
    assert!(!path.exists());
}
