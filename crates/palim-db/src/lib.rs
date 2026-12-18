#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Read-only, paginated SQLite viewing for Palim.
//!
//! A [`Viewer`] opens a database file strictly read-only and
//! serves schema listings and result pages. Results stream:
//! only one bounded page is ever materialized, cell previews
//! are truncated with their true lengths reported, parameters
//! are bound rather than interpolated, and every query runs
//! under a time budget enforced by SQLite's progress handler.
//! Writes are rejected by three independent layers (read-only
//! open plus `query_only`, an authorizer that denies every
//! non-read action, and a read-only check on the prepared
//! statement); there is no read-write mode in this crate.

mod error;
mod guard;
mod schema;
mod value;
mod viewer;

pub use error::{DbError, Result};
pub use guard::{check_single_statement, MAX_SQL_BYTES};
pub use schema::{ColumnInfo, Schema, SchemaObject, MAX_SCHEMA_OBJECTS};
pub use value::{Cell, Param, MAX_CELL_BYTES};
pub use viewer::{
    Page, Viewer, DEFAULT_QUERY_BUDGET, MAX_COLUMNS, MAX_PAGE_BYTES, MAX_PAGE_ROWS, MAX_PARAMS,
};
