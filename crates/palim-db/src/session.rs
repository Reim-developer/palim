//! One session interface over the three session types.
//!
//! [`Viewer`], [`Writable`], and [`PgSession`] keep their
//! own inherent APIs; this trait is the shared surface a
//! host registry needs, so it holds a `Box<dyn DbSession>`
//! instead of hand-matching every call across variants.
//! Read-only sessions refuse writes and transactions
//! through the same error the write path reports.

use crate::{
    ColumnInfo, DbError, Page, Param, PgSession, Result, Schema, Viewer, Writable, WriteOutcome,
};

/// The operations every database session offers.
pub trait DbSession: Send {
    /// Whether this session may write.
    fn writable(&self) -> bool;
    /// Whether an explicit transaction is open.
    fn in_transaction(&self) -> bool;
    /// Schema listing.
    ///
    /// # Errors
    ///
    /// As the session type's own schema call.
    fn schema(&mut self) -> Result<Schema>;
    /// Columns of one table or view.
    ///
    /// # Errors
    ///
    /// As the session type's own columns call.
    fn columns(&mut self, table: &str) -> Result<Vec<ColumnInfo>>;
    /// One page of a table or view.
    ///
    /// # Errors
    ///
    /// As the session type's own table page call.
    fn table_page(&mut self, table: &str, offset: usize, limit: usize) -> Result<Page>;
    /// One page of a read-only statement.
    ///
    /// # Errors
    ///
    /// As the session type's own query call.
    fn query_page(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page>;
    /// Executes one write statement.
    ///
    /// # Errors
    ///
    /// [`DbError::StatementRejected`] on a read-only
    /// session; otherwise as the session type's own
    /// execute call.
    fn execute(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome>;
    /// Begins an explicit transaction.
    ///
    /// # Errors
    ///
    /// [`DbError::StatementRejected`] on a read-only
    /// session or when one is already open.
    fn begin(&mut self) -> Result<()>;
    /// Commits the open transaction.
    ///
    /// # Errors
    ///
    /// [`DbError::StatementRejected`] when none is open.
    fn commit(&mut self) -> Result<()>;
    /// Rolls the open transaction back.
    ///
    /// # Errors
    ///
    /// [`DbError::StatementRejected`] when none is open.
    fn rollback(&mut self) -> Result<()>;
}

fn read_only() -> DbError {
    DbError::StatementRejected(
        "this database is open read-only; reopen it writable to modify it".to_owned(),
    )
}

impl DbSession for Viewer {
    fn writable(&self) -> bool {
        false
    }

    fn in_transaction(&self) -> bool {
        false
    }

    fn schema(&mut self) -> Result<Schema> {
        Viewer::schema(self)
    }

    fn columns(&mut self, table: &str) -> Result<Vec<ColumnInfo>> {
        Viewer::columns(self, table)
    }

    fn table_page(&mut self, table: &str, offset: usize, limit: usize) -> Result<Page> {
        Viewer::table_page(self, table, offset, limit)
    }

    fn query_page(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        Viewer::query_page(self, sql, params, offset, limit)
    }

    fn execute(&mut self, _sql: &str, _params: &[Param]) -> Result<WriteOutcome> {
        Err(read_only())
    }

    fn begin(&mut self) -> Result<()> {
        Err(read_only())
    }

    fn commit(&mut self) -> Result<()> {
        Err(read_only())
    }

    fn rollback(&mut self) -> Result<()> {
        Err(read_only())
    }
}

impl DbSession for Writable {
    fn writable(&self) -> bool {
        true
    }

    fn in_transaction(&self) -> bool {
        Writable::in_transaction(self)
    }

    fn schema(&mut self) -> Result<Schema> {
        Writable::schema(self)
    }

    fn columns(&mut self, table: &str) -> Result<Vec<ColumnInfo>> {
        Writable::columns(self, table)
    }

    fn table_page(&mut self, table: &str, offset: usize, limit: usize) -> Result<Page> {
        Writable::table_page(self, table, offset, limit)
    }

    fn query_page(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        Writable::query_page(self, sql, params, offset, limit)
    }

    fn execute(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome> {
        Writable::execute(self, sql, params)
    }

    fn begin(&mut self) -> Result<()> {
        Writable::begin(self)
    }

    fn commit(&mut self) -> Result<()> {
        Writable::commit(self)
    }

    fn rollback(&mut self) -> Result<()> {
        Writable::rollback(self)
    }
}

impl DbSession for PgSession {
    fn writable(&self) -> bool {
        PgSession::writable(self)
    }

    fn in_transaction(&self) -> bool {
        PgSession::in_transaction(self)
    }

    fn schema(&mut self) -> Result<Schema> {
        PgSession::schema(self)
    }

    fn columns(&mut self, table: &str) -> Result<Vec<ColumnInfo>> {
        PgSession::columns(self, table)
    }

    fn table_page(&mut self, table: &str, offset: usize, limit: usize) -> Result<Page> {
        PgSession::table_page(self, table, offset, limit)
    }

    fn query_page(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        PgSession::query_page(self, sql, params, offset, limit)
    }

    fn execute(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome> {
        PgSession::execute(self, sql, params)
    }

    fn begin(&mut self) -> Result<()> {
        PgSession::begin(self)
    }

    fn commit(&mut self) -> Result<()> {
        PgSession::commit(self)
    }

    fn rollback(&mut self) -> Result<()> {
        PgSession::rollback(self)
    }
}
