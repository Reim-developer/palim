//! Regression 007: a PostgreSQL statement budget below one
//! millisecond passed validation (only zero was refused) and
//! then truncated to `statement_timeout = 0`, which in
//! PostgreSQL disables the timeout instead of making it
//! strict. Budgets under 1 ms are now refused up front, in
//! both session types, matching the documented range.

use std::path::Path;
use std::time::Duration;

use palim_db::{DbError, PgConfig, PgSession, PgSslMode, Viewer};

#[test]
fn postgres_budget_below_one_millisecond_is_refused() {
    let config = PgConfig {
        host: "127.0.0.1".to_owned(),
        port: 1,
        database: "app".to_owned(),
        user: "reader".to_owned(),
        password: None,
        ssl_mode: PgSslMode::Disable,
        writable: false,
    };
    // Validation precedes connecting, so this never dials.
    let result = PgSession::connect_with_budget(config, Duration::from_micros(500));
    assert!(
        matches!(result, Err(DbError::InvalidRequest(_))),
        "sub-millisecond budget not refused: {:?}",
        result.err()
    );
}

#[test]
fn sqlite_budget_below_one_millisecond_is_refused() {
    let result =
        Viewer::open_with_budget(Path::new("does-not-exist.db"), Duration::from_micros(500));
    assert!(
        matches!(result, Err(DbError::InvalidRequest(_))),
        "sub-millisecond budget not refused: {:?}",
        result.err()
    );
}
