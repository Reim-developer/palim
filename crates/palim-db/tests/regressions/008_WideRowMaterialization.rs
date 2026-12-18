//! Regression 008: the page byte budget bounded only the
//! previews a page kept. One row of 256 columns holding
//! 4 MiB each still materialized about a GiB inside SQLite
//! before any preview was cut, because the per-value length
//! limit did not depend on how many values a row holds. The
//! length limit now scales with the result column count so
//! one row cannot materialize past the page budget, and it
//! is restored after the page so later queries and writes
//! keep the full per-value allowance.

use std::path::PathBuf;

use palim_db::{Cell, Viewer, Writable};

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let path = guard.path().join("fixture.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);")
        .unwrap();
    drop(connection);
    (guard, path)
}

#[test]
fn wide_row_cannot_materialize_past_the_page_budget() {
    let (_guard, path) = fixture();
    let viewer = Viewer::open(&path).unwrap();
    // 256 columns of 1 MiB: a quarter GiB in one row before
    // the fix, refused by the scaled length limit after it.
    let wide = format!("SELECT {}", vec!["zeroblob(1048576)"; 256].join(", "));
    let result = viewer.query_page(&wide, &[], 0, 10);
    assert!(
        result.is_err(),
        "wide row materialized instead of being refused: {:?}",
        result.map(|page| page.rows.len())
    );

    // The same values at a width that fits the budget read
    // fine: 256 columns of 32 KiB is exactly the page budget.
    let fits = format!("SELECT {}", vec!["zeroblob(32768)"; 256].join(", "));
    let page = viewer.query_page(&fits, &[], 0, 10).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].len(), 256);

    // The scaled limit does not leak into later queries: one
    // large value still previews with its true length.
    let page = viewer
        .query_page("SELECT zeroblob(4194304)", &[], 0, 10)
        .unwrap();
    let Cell::Blob {
        bytes, truncated, ..
    } = &page.rows[0][0]
    else {
        panic!("expected blob cell, got {:?}", page.rows[0][0]);
    };
    assert_eq!(*bytes, 4_194_304);
    assert!(truncated);
}

#[test]
fn wide_returning_row_is_bounded_and_the_limit_is_restored() {
    let (_guard, path) = fixture();
    let mut session = Writable::open(&path).unwrap();
    // RETURNING rows are stepped over, not shown, but each
    // one is still materialized inside SQLite.
    let wide = format!(
        "INSERT INTO notes (body) VALUES ('x') RETURNING {}",
        vec!["zeroblob(1048576)"; 256].join(", ")
    );
    assert!(
        session.execute(&wide, &[]).is_err(),
        "wide RETURNING row materialized instead of being refused"
    );
    // The scaled limit does not leak into later writes: a
    // body far past 32 KiB still inserts.
    session
        .execute(
            "INSERT INTO notes (body) VALUES (printf('%.*c', 100000, 'x'))",
            &[],
        )
        .unwrap();
}
