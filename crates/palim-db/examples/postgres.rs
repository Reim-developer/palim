//! Example: connect to PostgreSQL with explicit config and
//! page one query. Connection fields come from the
//! environment so no credential is written in code; the
//! session is read-only unless PALIM_PG_WRITABLE=1.
//!
//! Run with: `PALIM_PG_HOST=localhost PALIM_PG_DATABASE=app
//! PALIM_PG_USER=reader cargo run -p palim-db --example postgres`

use palim_db::{PgConfig, PgSession, PgSslMode};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = PgConfig {
        host: std::env::var("PALIM_PG_HOST")?,
        port: std::env::var("PALIM_PG_PORT")
            .unwrap_or_else(|_| "5432".to_owned())
            .parse()?,
        database: std::env::var("PALIM_PG_DATABASE")?,
        user: std::env::var("PALIM_PG_USER")?,
        password: std::env::var("PALIM_PG_PASSWORD").ok(),
        ssl_mode: if std::env::var("PALIM_PG_SSL").is_ok_and(|value| value == "disable") {
            PgSslMode::Disable
        } else {
            PgSslMode::Require
        },
        writable: std::env::var("PALIM_PG_WRITABLE").is_ok_and(|value| value == "1"),
    };
    let mut session = PgSession::connect(config)?;
    for table in session.schema()?.tables {
        println!("table {}", table.name);
    }
    let page = session.query_page("SELECT 1 AS one", &[], 0, 10)?;
    println!("{:?}", page.rows);
    Ok(())
}
