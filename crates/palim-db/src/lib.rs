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
//! budget enforced by SQLite's progress handler.

mod error;
mod guard;
mod schema;
mod value;
mod viewer;
mod writable;

pub use error::{DbError, Result};
pub use guard::{check_single_statement, check_write_statement, MAX_SQL_BYTES};
pub use schema::{ColumnInfo, Schema, SchemaObject, MAX_SCHEMA_OBJECTS};
pub use value::{Cell, Param, MAX_CELL_BYTES};
pub use viewer::{
    Page, Viewer, DEFAULT_QUERY_BUDGET, MAX_COLUMNS, MAX_PAGE_BYTES, MAX_PAGE_ROWS, MAX_PARAMS,
};
pub use writable::{Writable, WriteOutcome};
