//! Viewer behavior against a real database file, including
//! hostile statements that must not write, attach, load code,
//! or run forever.

use std::path::PathBuf;
use std::time::Duration;

use palim_db::{Cell, DbError, Param, Viewer};

fn fixture(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("palim-db-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("fixture.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL, data BLOB);
             CREATE INDEX notes_body ON notes(body);
             CREATE VIEW note_bodies AS SELECT id, body FROM notes;
             CREATE TABLE \"odd \"\"name\"\"\" (value TEXT);",
        )
        .unwrap();
    for id in 0..250 {
        connection
            .execute(
                "INSERT INTO notes (id, body, data) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, format!("note {id}"), vec![0xabu8; 64]],
            )
            .unwrap();
    }
    connection
        .execute("INSERT INTO \"odd \"\"name\"\"\" VALUES ('quoted')", [])
        .unwrap();
    drop(connection);
    path
}

#[test]
fn schema_lists_tables_views_indexes_and_columns() {
    let viewer = Viewer::open(&fixture("schema")).unwrap();
    let schema = viewer.schema().unwrap();
    let tables: Vec<&str> = schema.tables.iter().map(|t| t.name.as_str()).collect();
    assert!(tables.contains(&"notes"), "{tables:?}");
    assert_eq!(schema.views.len(), 1);
    assert_eq!(schema.views[0].name, "note_bodies");
    assert!(schema.indexes.iter().any(|i| i.name == "notes_body"));
    assert!(!schema.truncated);

    let columns = viewer.columns("notes").unwrap();
    assert_eq!(columns.len(), 3);
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].primary_key_position, 1);
    assert!(columns[1].not_null);
    assert!(viewer.columns("missing").is_err());
    assert!(viewer.columns("notes; DROP TABLE notes").is_err());
}

#[test]
fn table_pages_stream_without_loading_everything() {
    let viewer = Viewer::open(&fixture("pages")).unwrap();
    let first = viewer.table_page("notes", 0, 100).unwrap();
    assert_eq!(first.rows.len(), 100);
    assert!(first.has_more);
    assert_eq!(first.columns, vec!["id", "body", "data"]);
    let last = viewer.table_page("notes", 200, 100).unwrap();
    assert_eq!(last.rows.len(), 50);
    assert!(!last.has_more);
    let past = viewer.table_page("notes", 10_000, 100).unwrap();
    assert!(past.rows.is_empty());
    assert!(!past.has_more);
    // The cap is reported, not silent.
    let capped = viewer.table_page("notes", 0, 100_000).unwrap();
    assert_eq!(capped.limit, palim_db::MAX_PAGE_ROWS);
    assert_eq!(capped.rows.len(), 250);
    assert!(viewer.table_page("notes", 0, 0).is_err());
    assert!(viewer
        .table_page("notes\"; DROP TABLE notes; --", 0, 10)
        .is_err());
    // A table whose name needs quoting still browses.
    let odd = viewer.table_page("odd \"name\"", 0, 10).unwrap();
    assert_eq!(odd.rows.len(), 1);
}

#[test]
fn query_binds_parameters_and_pages() {
    let viewer = Viewer::open(&fixture("query")).unwrap();
    let page = viewer
        .query_page(
            "SELECT id, body FROM notes WHERE id > ?1 ORDER BY id",
            &[Param::Integer { value: 240 }],
            0,
            5,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 5);
    assert!(page.has_more);
    assert_eq!(page.rows[0][0], Cell::Integer { value: 241 });

    // Injection through a parameter is data, not syntax.
    let page = viewer
        .query_page(
            "SELECT id FROM notes WHERE body = ?1",
            &[Param::Text {
                value: "x' OR '1'='1".to_owned(),
            }],
            0,
            5,
        )
        .unwrap();
    assert!(page.rows.is_empty());
}

#[test]
fn writes_and_escapes_are_rejected() {
    let path = fixture("hostile");
    let before = std::fs::read(&path).unwrap();
    let viewer = Viewer::open(&path).unwrap();
    for sql in [
        "INSERT INTO notes VALUES (999, 'x', NULL)",
        "UPDATE notes SET body = 'x'",
        "DELETE FROM notes",
        "DROP TABLE notes",
        "CREATE TABLE evil (x)",
        "CREATE TEMP TABLE evil (x)",
        "ALTER TABLE notes ADD COLUMN x",
        "ATTACH 'other.db' AS other",
        "PRAGMA writable_schema = ON",
        "PRAGMA journal_mode = WAL",
        "PRAGMA user_version = 7",
        "WITH x AS (SELECT 1) INSERT INTO notes SELECT * FROM x",
        "SELECT load_extension('evil.so')",
        "SELECT readfile('/etc/passwd')",
        "SELECT 1; DROP TABLE notes",
        "BEGIN",
        "VACUUM",
        "REINDEX",
        "CREATE VIRTUAL TABLE evil USING dbstat",
    ] {
        let result = viewer.query_page(sql, &[], 0, 10);
        assert!(result.is_err(), "accepted: {sql}");
    }
    // Read pragmas still work.
    assert!(viewer
        .query_page("PRAGMA table_info(notes)", &[], 0, 10)
        .is_ok());
    drop(viewer);
    assert_eq!(std::fs::read(&path).unwrap(), before, "file changed");
}

#[test]
fn unbounded_query_is_interrupted_by_the_budget() {
    let viewer = Viewer::open_with_budget(&fixture("budget"), Duration::from_millis(200)).unwrap();
    let result = viewer.query_page(
        "WITH RECURSIVE spin(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM spin) \
         SELECT count(*) FROM spin",
        &[],
        0,
        10,
    );
    assert!(matches!(result, Err(DbError::TimedOut)), "{result:?}");
    // The viewer stays usable after an interruption.
    assert!(viewer.query_page("SELECT 1", &[], 0, 1).is_ok());
}

#[test]
fn non_database_files_are_rejected() {
    let directory =
        std::env::temp_dir().join(format!("palim-db-test-{}-plain", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let text = directory.join("notes.txt");
    std::fs::write(&text, "hello, not a database").unwrap();
    assert!(matches!(Viewer::open(&text), Err(DbError::NotSqlite(_))));
    assert!(matches!(
        Viewer::open(&directory.join("missing.db")),
        Err(DbError::NotAFile(_))
    ));
    assert!(matches!(
        Viewer::open(&directory),
        Err(DbError::NotAFile(_))
    ));
    let empty = directory.join("empty.db");
    std::fs::write(&empty, "").unwrap();
    assert!(matches!(Viewer::open(&empty), Err(DbError::NotSqlite(_))));
}

#[test]
fn hostile_sql_never_panics() {
    let viewer = Viewer::open(&fixture("fuzz")).unwrap();
    // Deterministic pseudo-random statements from SQL fragments.
    let fragments = [
        "SELECT",
        "FROM",
        "notes",
        "WHERE",
        "';",
        "--",
        "/*",
        "*/",
        "(",
        ")",
        "?",
        "PRAGMA",
        "DROP",
        "\"",
        "'",
        "[",
        "]",
        "UNION",
        "1",
        "\u{0}",
        "é",
        "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
    ];
    let mut state = 0x2545_f491_4f6c_dd1du64;
    for _ in 0..2_000 {
        let mut sql = String::new();
        for _ in 0..12 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            sql.push_str(fragments[(state % fragments.len() as u64) as usize]);
            sql.push(' ');
        }
        let _ = viewer.query_page(&sql, &[], 0, 5);
    }
}

#[test]
fn in_statement_limit_cannot_exceed_the_page_cap() {
    let viewer = Viewer::open(&fixture("cap")).unwrap();
    let page = viewer
        .query_page("SELECT id FROM notes LIMIT 1000000", &[], 0, 10)
        .unwrap();
    assert_eq!(page.rows.len(), 10);
    assert!(page.has_more);
    let view_page = viewer.table_page("note_bodies", 0, 5).unwrap();
    assert_eq!(view_page.rows.len(), 5);
    assert_eq!(view_page.columns, vec!["id", "body"]);
}
