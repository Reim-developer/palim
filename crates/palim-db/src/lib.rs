#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Paginated database sessions for Palim.
//!
//! A [`Viewer`] opens a SQLite database file strictly
//! read-only and serves schema listings and result pages.
//! Writing requires the separate, explicit [`Writable`]
//! session with its own transaction calls; a viewer cannot
//! be upgraded into a writer, and transaction control never
//! hides inside statement text.
//!
//! In both modes results stream: only one bounded page is
//! ever materialized, cell previews are truncated with their
//! true lengths reported, parameters are bound rather than
//! interpolated, and every statement runs under a time
//! budget: SQLite's progress handler for files, the
//! server's statement timeout for PostgreSQL.
//!
//! PostgreSQL connects only with explicit [`PgConfig`]:
//! TLS verified unless explicitly disabled, read-only
//! enforced by the server unless write access is explicitly
//! requested, and the password held only in memory.

//! # Example
//!
//! ```
//! use palim_db::check_read_statement;
//!
//! assert!(check_read_statement("SELECT id FROM notes").is_ok());
//! assert!(check_read_statement("DELETE FROM notes").is_err());
//! ```

mod error;
mod guard;
mod postgres;
mod postgres_types;
mod schema;
mod session;
mod value;
mod viewer;
mod writable;

pub use error::{DbError, Result};
pub use guard::{
    check_read_statement, check_single_statement, check_write_statement, MAX_SQL_BYTES,
};
pub use postgres::{PgConfig, PgSession, PgSslMode};
pub use schema::{ColumnInfo, Schema, SchemaObject, MAX_SCHEMA_OBJECTS};
pub use session::DbSession;
pub use value::{Cell, Param, MAX_CELL_BYTES};
pub use viewer::{
    Page, Viewer, DEFAULT_QUERY_BUDGET, MAX_COLUMNS, MAX_PAGE_BYTES, MAX_PAGE_ROWS, MAX_PARAMS,
};
pub use writable::{Writable, WriteOutcome};
