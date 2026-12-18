//! PostgreSQL session against a real server, opt-in because
//! it needs one: set PALIM_TEST_PG_HOST, PALIM_TEST_PG_PORT,
//! PALIM_TEST_PG_DATABASE, PALIM_TEST_PG_USER, and optionally
//! PALIM_TEST_PG_PASSWORD, then run with `--ignored`. The
//! test creates and drops its own table; point it at a
//! throwaway database.

use palim_db::{Param, PgConfig, PgSession, PgSslMode};

fn config(writable: bool) -> PgConfig {
    PgConfig {
        host: std::env::var("PALIM_TEST_PG_HOST").expect("PALIM_TEST_PG_HOST"),
        port: std::env::var("PALIM_TEST_PG_PORT")
            .expect("PALIM_TEST_PG_PORT")
            .parse()
            .unwrap(),
        database: std::env::var("PALIM_TEST_PG_DATABASE").expect("PALIM_TEST_PG_DATABASE"),
        user: std::env::var("PALIM_TEST_PG_USER").expect("PALIM_TEST_PG_USER"),
        password: std::env::var("PALIM_TEST_PG_PASSWORD").ok(),
        ssl_mode: PgSslMode::Disable,
        writable,
    }
}

#[test]
#[ignore = "needs a PostgreSQL server named by PALIM_TEST_PG_*"]
fn session_pages_writes_and_rolls_back() {
    let mut writer = PgSession::connect(config(true)).unwrap();
    let _ = writer.execute("DROP TABLE IF EXISTS palim_test_notes", &[]);
    writer
        .execute(
            "CREATE TABLE palim_test_notes (id bigint PRIMARY KEY, body text, price numeric(10,2))",
            &[],
        )
        .unwrap();
    writer.begin().unwrap();
    let outcome = writer
        .execute(
            "INSERT INTO palim_test_notes VALUES ($1, $2, $3)",
            &[
                Param::Integer { value: 1 },
                Param::Text {
                    value: "first".to_owned(),
                },
                Param::Text {
                    value: "12.30".to_owned(),
                },
            ],
        )
        .unwrap();
    assert_eq!(outcome.rows_affected, 1);
    assert!(outcome.in_transaction);
    writer.rollback().unwrap();

    writer
        .execute(
            "INSERT INTO palim_test_notes VALUES (1, 'kept', 12.30), (2, 'also kept', 0.01)",
            &[],
        )
        .unwrap();

    let schema = writer.schema().unwrap();
    assert!(
        schema
            .tables
            .iter()
            .any(|table| table.name.ends_with(".palim_test_notes")),
        "{:?}",
        schema.tables.iter().map(|t| &t.name).collect::<Vec<_>>()
    );
    let page = writer
        .query_page(
            "SELECT id, body, price FROM palim_test_notes ORDER BY id",
            &[],
            0,
            1,
        )
        .unwrap();
    assert_eq!(page.rows.len(), 1);
    assert!(page.has_more);
    match &page.rows[0][2] {
        palim_db::Cell::Text { value, .. } => assert_eq!(value, "12.30"),
        other => panic!("numeric cell: {other:?}"),
    }

    /* Read-only session: refused by this client, and the
     * server would refuse it too. */
    let mut reader = PgSession::connect(config(false)).unwrap();
    assert!(reader.execute("DELETE FROM palim_test_notes", &[]).is_err());
    assert_eq!(
        reader
            .table_page("public.palim_test_notes", 0, 10)
            .unwrap()
            .rows
            .len(),
        2
    );

    writer.execute("DROP TABLE palim_test_notes", &[]).unwrap();
}
