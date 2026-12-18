//! Explicit write sessions for SQLite.
//!
//! [`Viewer`] is read-only and stays that way. Writing
//! requires opening this separate type, which is the opt-in:
//! nothing upgrades a viewer, and no statement run through a
//! viewer can write. A write session still cannot reach
//! outside its one file (see the write authorizer in
//! `guard.rs`), still pages reads, and still runs every
//! statement under the same time budget.
//!
//! Transactions are explicit API calls. A statement executed
//! outside a transaction is atomic on its own (SQLite
//! autocommit); [`Writable::begin`] groups statements until
//! [`Writable::commit`] or [`Writable::rollback`]. Statement
//! text naming transaction control is refused, so a pasted
//! script cannot commit behind the caller's back. Dropping
//! a session with a transaction open rolls it back.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::guard;
use crate::viewer::{DEFAULT_QUERY_BUDGET, MAX_PARAMS};
use crate::{ColumnInfo, DbError, Page, Param, Result, Schema, Viewer};

/// What one executed write statement did.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct WriteOutcome {
    /// Rows inserted, updated, or deleted, as SQLite counts
    /// them. Schema statements report 0.
    pub rows_affected: u64,
    /// Rowid of the most recent insert on this connection,
    /// or 0 when nothing was inserted.
    pub last_insert_rowid: i64,
    /// Whether a transaction is still open after the
    /// statement, so the caller can show that state once
    /// instead of tracking it separately.
    pub in_transaction: bool,
}

/// A SQLite database opened for explicit writing.
///
/// Reads page exactly as in [`Viewer`]; writes go through
/// [`Writable::execute`]. The file must already exist as a
/// SQLite database: opening never creates one.
pub struct Writable {
    session: Viewer,
    in_transaction: bool,
}

impl Writable {
    /// Opens `path` for writing with the default budget.
    ///
    /// # Errors
    ///
    /// As [`Viewer::open`], plus a SQLite error when the file
    /// cannot be opened read-write.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_budget(path, DEFAULT_QUERY_BUDGET)
    }

    /// Opens `path` for writing with a caller-chosen budget.
    ///
    /// # Errors
    ///
    /// As [`Writable::open`].
    pub fn open_with_budget(path: &Path, budget: Duration) -> Result<Self> {
        Ok(Self {
            session: Viewer::open_mode(path, budget, true)?,
            in_transaction: false,
        })
    }

    /// Path this session opened.
    #[must_use]
    pub fn path(&self) -> &Path {
        self.session.path()
    }

    /// Whether an explicit transaction is open.
    #[must_use]
    pub const fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    /// Schema listing, as in [`Viewer::schema`].
    ///
    /// # Errors
    ///
    /// As [`Viewer::schema`].
    pub fn schema(&self) -> Result<Schema> {
        self.session.schema()
    }

    /// Columns of one table or view, as in
    /// [`Viewer::columns`].
    ///
    /// # Errors
    ///
    /// As [`Viewer::columns`].
    pub fn columns(&self, table: &str) -> Result<Vec<ColumnInfo>> {
        self.session.columns(table)
    }

    /// One page of a read-only statement, as in
    /// [`Viewer::query_page`]. Reads inside an open
    /// transaction see its uncommitted writes.
    ///
    /// # Errors
    ///
    /// As [`Viewer::query_page`].
    pub fn query_page(
        &self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        self.session.query_page(sql, params, offset, limit)
    }

    /// One page of a table or view, as in
    /// [`Viewer::table_page`].
    ///
    /// # Errors
    ///
    /// As [`Viewer::table_page`].
    pub fn table_page(&self, table: &str, offset: usize, limit: usize) -> Result<Page> {
        self.session.table_page(table, offset, limit)
    }

    /// Executes one write statement with bound parameters.
    ///
    /// Outside a transaction the statement commits atomically
    /// on its own; inside one it joins the transaction and
    /// nothing is durable until [`Writable::commit`]. A
    /// read-only statement is refused here so the caller
    /// cannot mistake a query for a write; use
    /// [`Writable::query_page`] for reads. `RETURNING` rows
    /// are stepped over and counted, not returned: the
    /// outcome reports how many rows the statement affected,
    /// and reading the values is a query.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] for transaction
    /// control, attach, vacuum, pragma, multi-statement, and
    /// read-only input; [`DbError::TimedOut`] when the budget
    /// runs out (an open transaction stays open, for the
    /// caller to roll back); and a SQLite error otherwise. A
    /// failed statement inside a transaction does not end it.
    pub fn execute(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome> {
        guard::check_write_statement(sql)?;
        if params.len() > MAX_PARAMS {
            return Err(DbError::InvalidRequest(format!(
                "at most {MAX_PARAMS} parameters"
            )));
        }
        let bound: Vec<rusqlite::types::Value> =
            params.iter().map(Param::to_sql).collect::<Result<_>>()?;
        self.session.arm_deadline();
        let result = self.execute_bound(sql, &bound);
        self.session.disarm_deadline();
        let rows_affected = result?;
        Ok(WriteOutcome {
            rows_affected,
            last_insert_rowid: self.session.connection().last_insert_rowid(),
            in_transaction: self.in_transaction,
        })
    }

    fn execute_bound(&self, sql: &str, bound: &[rusqlite::types::Value]) -> Result<u64> {
        let connection = self.session.connection();
        let mut statement = connection.prepare(sql).map_err(|error| {
            if error.to_string().contains("not authorized") {
                DbError::StatementRejected("statement reaches outside this database".to_owned())
            } else {
                Viewer::map_step_error(error)
            }
        })?;
        if statement.readonly() {
            return Err(DbError::StatementRejected(
                "statement does not write; run it as a query".to_owned(),
            ));
        }
        /* RETURNING rows are stepped over, but SQLite still
         * materializes each one: scale the per-value length
         * limit by the returned column count, as a page does,
         * and restore it whatever the write does. A write
         * returning nothing keeps the full allowance. */
        self.session.apply_value_limit(statement.column_count());
        let result = Self::step_write(&mut statement, bound, connection);
        drop(statement);
        self.session.restore_value_limit();
        result
    }

    fn step_write(
        statement: &mut rusqlite::Statement<'_>,
        bound: &[rusqlite::types::Value],
        connection: &rusqlite::Connection,
    ) -> Result<u64> {
        /* Step to completion so RETURNING rows and triggers
         * finish; the deadline interrupts a runaway write
         * the same way it interrupts a runaway read. */
        let mut rows = statement
            .query(rusqlite::params_from_iter(bound.iter()))
            .map_err(Viewer::map_step_error)?;
        while rows.next().map_err(Viewer::map_step_error)?.is_some() {}
        drop(rows);
        Ok(connection.changes())
    }

    /// Begins an explicit transaction. Statements executed
    /// after this are grouped until commit or rollback.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] when a
    /// transaction is already open; nesting is not implicit.
    pub fn begin(&mut self) -> Result<()> {
        if self.in_transaction {
            return Err(DbError::StatementRejected(
                "a transaction is already open".to_owned(),
            ));
        }
        self.session
            .connection()
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(Viewer::map_step_error)?;
        self.in_transaction = true;
        Ok(())
    }

    /// Commits the open transaction, making its writes
    /// durable.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] when no
    /// transaction is open. A failed commit leaves the
    /// transaction open for rollback.
    pub fn commit(&mut self) -> Result<()> {
        if !self.in_transaction {
            return Err(DbError::StatementRejected(
                "no transaction is open".to_owned(),
            ));
        }
        self.session
            .connection()
            .execute_batch("COMMIT")
            .map_err(Viewer::map_step_error)?;
        self.in_transaction = false;
        Ok(())
    }

    /// Rolls the open transaction back, discarding its
    /// writes.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] when no
    /// transaction is open.
    pub fn rollback(&mut self) -> Result<()> {
        if !self.in_transaction {
            return Err(DbError::StatementRejected(
                "no transaction is open".to_owned(),
            ));
        }
        self.session
            .connection()
            .execute_batch("ROLLBACK")
            .map_err(Viewer::map_step_error)?;
        self.in_transaction = false;
        Ok(())
    }
}

impl Drop for Writable {
    fn drop(&mut self) {
        /* An abandoned transaction must not commit by
         * accident. SQLite would roll back on close anyway;
         * doing it here keeps the rule in this type, not in
         * connection teardown order. */
        if self.in_transaction {
            let _ = self.session.connection().execute_batch("ROLLBACK");
        }
    }
}
