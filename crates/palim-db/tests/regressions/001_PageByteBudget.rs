//! Regression 001: a page was bounded only by rows and
//! columns, so 1,000 rows of 256 eight-KiB cell previews
//! materialized roughly two GiB. A page now also has a total
//! byte budget; hitting it stops the page early, reports
//! `truncated`, and keeps `has_more` true.

use std::path::PathBuf;

use palim_db::{Cell, Viewer, MAX_PAGE_BYTES};

fn fixture(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("palim-db-regression-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("fixture.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE wide (body TEXT NOT NULL);
             CREATE TABLE wide8 (a TEXT, b TEXT, c TEXT, d TEXT,
                                 e TEXT, f TEXT, g TEXT, h TEXT);",
        )
        .unwrap();
    let body = "x".repeat(8_000);
    for _ in 0..200 {
        connection
            .execute("INSERT INTO wide (body) VALUES (?1)", [&body])
            .unwrap();
        connection
            .execute(
                "INSERT INTO wide8 VALUES (?1, ?1, ?1, ?1, ?1, ?1, ?1, ?1)",
                [&body],
            )
            .unwrap();
    }
    drop(connection);
    path
}

#[test]
fn wide_page_stops_at_the_byte_budget_and_says_so() {
    let viewer = Viewer::open(&fixture("budget")).unwrap();
    // Eight 8,000-byte previews per row: 200 rows would
    // materialize about 12.8 MB, past the 8 MiB budget.
    let page = viewer
        .query_page(
            "SELECT body, body, body, body, body, body, body, body FROM wide",
            &[],
            0,
            1_000,
        )
        .unwrap();
    assert!(page.truncated, "byte budget must report truncation");
    assert!(page.has_more, "the row that did not fit exists");
    assert!(!page.rows.is_empty(), "a truncated page is never empty");
    assert!(
        page.rows.len() < 200,
        "page stopped early: {}",
        page.rows.len()
    );
    let materialized: usize = page
        .rows
        .iter()
        .flatten()
        .map(|cell| match cell {
            Cell::Text { value, .. } => value.len(),
            _ => 0,
        })
        .sum();
    assert!(
        materialized <= MAX_PAGE_BYTES,
        "materialized {materialized} bytes over the {MAX_PAGE_BYTES} budget"
    );

    // Paging continues from where the truncated page stopped.
    let rest = viewer
        .query_page("SELECT body FROM wide", &[], page.rows.len(), 1_000)
        .unwrap();
    assert_eq!(rest.rows.len(), 200 - page.rows.len());
    assert!(!rest.truncated);
    assert!(!rest.has_more);
}

#[test]
fn table_page_reports_byte_truncation() {
    let viewer = Viewer::open(&fixture("table-budget")).unwrap();
    let page = viewer.table_page("wide8", 0, 1_000).unwrap();
    assert!(page.truncated);
    assert!(page.has_more);
    assert!(page.rows.len() < 200);
}

#[test]
fn ordinary_page_is_not_truncated() {
    let viewer = Viewer::open(&fixture("ordinary")).unwrap();
    let page = viewer.table_page("wide", 0, 10).unwrap();
    assert_eq!(page.rows.len(), 10);
    assert!(page.has_more);
    assert!(!page.truncated);
}
