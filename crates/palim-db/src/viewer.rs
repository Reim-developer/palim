//! Opening a database read-only and streaming result pages.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::guard;
use crate::schema::quote_identifier;
use crate::{Cell, DbError, Param, Result};

/// Most rows one page may carry. Pages are the only result
/// materialization: rows before and after the page are stepped
/// over or never reached, never collected.
pub const MAX_PAGE_ROWS: usize = 1_000;

/// Most materialized bytes one page may carry.
///
/// Column names and cell previews count. The row and column
/// caps alone do not bound a page: 1,000 rows of 256
/// eight-KiB previews would be two GiB. A page that hits
/// this budget stops early and reports `truncated`; the
/// rows it holds are whole.
pub const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

/// Most columns one result may carry.
pub const MAX_COLUMNS: usize = 256;

/// Most parameters one statement may bind.
pub const MAX_PARAMS: usize = 256;

/// Largest single value SQLite may materialize, in bytes.
/// During a page this is scaled down by the result column
/// count (see [`Viewer::apply_value_limit`]) so one row of
/// many wide values cannot materialize past
/// [`MAX_PAGE_BYTES`] before its previews are cut.
const MAX_VALUE_BYTES: usize = 4 * 1024 * 1024;

/// Default per-query time budget. A query that runs past it is
/// interrupted by SQLite's progress handler, which is what
/// stops an unbounded recursive CTE or a cross join.
pub const DEFAULT_QUERY_BUDGET: Duration = Duration::from_secs(5);

/// One page of a result set.
#[derive(Clone, Debug, Serialize)]
pub struct Page {
    /// Column names, in result order.
    pub columns: Vec<String>,
    /// Rows in this page, each with one cell per column.
    pub rows: Vec<Vec<Cell>>,
    /// Offset this page started at.
    pub offset: usize,
    /// Effective page size after the [`MAX_PAGE_ROWS`] cap.
    pub limit: usize,
    /// Whether at least one more row exists past this page.
    pub has_more: bool,
    /// Whether the [`MAX_PAGE_BYTES`] budget cut this page
    /// short of `limit` rows. `has_more` is then also true:
    /// the row that did not fit exists.
    pub truncated: bool,
}

/// A SQLite database opened strictly read-only.
///
/// The connection cannot write: the file is opened with
/// `SQLITE_OPEN_READ_ONLY`, `PRAGMA query_only` is set, an
/// authorizer denies every non-read action, and each prepared
/// statement must report itself read-only before it runs.
/// Writing is a separate, explicit type:
/// [`crate::Writable`]. The shared session machinery lives
/// here so both modes page, bound, and time out identically;
/// only the open flags, pragmas, and authorizer differ.
pub struct Viewer {
    connection: Connection,
    path: PathBuf,
    deadline_ms: Arc<AtomicU64>,
    base: Instant,
    budget: Duration,
}

impl Viewer {
    /// Opens `path` read-only with the default query budget.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::NotAFile`] when the path is missing
    /// or not a regular file, [`DbError::NotSqlite`] when the
    /// header is not SQLite's, and a SQLite error when the
    /// file cannot be opened read-only (for example a WAL
    /// database whose write-ahead log cannot be recovered
    /// without write access).
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_budget(path, DEFAULT_QUERY_BUDGET)
    }

    /// Opens `path` read-only with a caller-chosen query
    /// budget, at most 60 seconds.
    ///
    /// # Errors
    ///
    /// As [`Viewer::open`], plus [`DbError::InvalidRequest`]
    /// for a zero or oversized budget.
    pub fn open_with_budget(path: &Path, budget: Duration) -> Result<Self> {
        Self::open_mode(path, budget, false)
    }

    /// Opens the shared session in one mode. `writable` is
    /// reachable only from [`crate::Writable::open`]; the
    /// public viewer constructors always pass `false`.
    pub(crate) fn open_mode(path: &Path, budget: Duration, writable: bool) -> Result<Self> {
        if budget < Duration::from_millis(1) || budget > Duration::from_secs(60) {
            return Err(DbError::InvalidRequest(
                "query budget must be between 1ms and 60s".to_owned(),
            ));
        }
        let metadata =
            std::fs::metadata(path).map_err(|_| DbError::NotAFile(path.to_path_buf()))?;
        if !metadata.is_file() {
            return Err(DbError::NotAFile(path.to_path_buf()));
        }
        check_header(path)?;

        /* Neither mode creates a missing file: the header
         * check above already required an existing SQLite
         * database, and silently creating one where the user
         * pointed at a typo would be a side effect. */
        let flags = if writable {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let mut connection =
            Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        // Bounded memory: a small page cache, no mmap of a
        // potentially huge file, and temp data spilled to
        // SQLite temp files. `temp_store = MEMORY` looks
        // read-only but is not bounded: a DISTINCT or sort
        // over generated rows holds its whole temp b-tree in
        // RAM (hundreds of MiB on a million wide rows), while
        // FILE keeps RAM near the page cache. Temp files are
        // SQLite's own, deleted on close; the database file
        // itself is never written.
        if writable {
            /* Foreign keys are enforced in write mode: a
             * session that can write must not silently break
             * the schema's own integrity rules. Journal mode
             * is left exactly as the file has it. */
            connection.execute_batch(
                "PRAGMA foreign_keys = ON; \
                 PRAGMA cache_size = -8000; \
                 PRAGMA mmap_size = 0; \
                 PRAGMA temp_store = FILE; \
                 PRAGMA busy_timeout = 2000;",
            )?;
        } else {
            connection.execute_batch(
                "PRAGMA query_only = ON; \
                 PRAGMA cache_size = -8000; \
                 PRAGMA mmap_size = 0; \
                 PRAGMA temp_store = FILE; \
                 PRAGMA busy_timeout = 2000;",
            )?;
        }
        apply_limits(&connection);
        if writable {
            connection.authorizer(Some(guard::authorize_write))?;
        } else {
            connection.authorizer(Some(guard::authorize))?;
        }

        let base = Instant::now();
        let deadline_ms = Arc::new(AtomicU64::new(u64::MAX));
        let handler_deadline = Arc::clone(&deadline_ms);
        connection.progress_handler(
            1_000,
            Some(move || {
                let elapsed = u64::try_from(base.elapsed().as_millis()).unwrap_or(u64::MAX);
                elapsed > handler_deadline.load(Ordering::Relaxed)
            }),
        )?;

        Ok(Self {
            connection,
            path: path.to_path_buf(),
            deadline_ms,
            base,
            budget,
        })
    }

    /// Path this viewer opened.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs one read-only statement and returns one page.
    ///
    /// Rows are stepped lazily: `offset` rows are stepped over
    /// without being collected, at most `limit` rows (capped
    /// at [`MAX_PAGE_ROWS`]) and [`MAX_PAGE_BYTES`] of
    /// materialized page are collected, and one extra step
    /// decides `has_more`. Re-running for the next page
    /// re-executes the statement; no cursor or lock is held
    /// between pages.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::NotReadOnly`] for writes, multiple
    /// statements, and denied pragmas or functions;
    /// [`DbError::TimedOut`] when the query budget runs out;
    /// and a SQLite error for malformed SQL.
    pub fn query_page(
        &self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        guard::check_read_statement(sql)?;
        if params.len() > MAX_PARAMS {
            return Err(DbError::InvalidRequest(format!(
                "at most {MAX_PARAMS} parameters"
            )));
        }
        if limit == 0 {
            return Err(DbError::InvalidRequest(
                "page limit must be at least 1".to_owned(),
            ));
        }
        let limit = limit.min(MAX_PAGE_ROWS);
        self.query_page_capped(sql, params, offset, limit)
    }

    fn query_page_capped(
        &self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        let bound: Vec<rusqlite::types::Value> =
            params.iter().map(Param::to_sql).collect::<Result<_>>()?;

        self.arm_deadline();
        let result = self.run_page(sql, &bound, offset, limit);
        self.deadline_ms.store(u64::MAX, Ordering::Relaxed);
        result
    }

    /// One page of a table or view, in storage order. The name
    /// must exist in the schema; it is then quoted as an
    /// identifier, and limit and offset are bound parameters.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::InvalidRequest`] for an unknown
    /// table or view, and as [`Viewer::query_page`] otherwise.
    pub fn table_page(&self, table: &str, offset: usize, limit: usize) -> Result<Page> {
        if limit == 0 {
            return Err(DbError::InvalidRequest(
                "page limit must be at least 1".to_owned(),
            ));
        }
        // Existence check first: only schema names are ever
        // interpolated, and then only quoted.
        let _ = self.columns(table)?;
        let sql = format!(
            "SELECT * FROM {} LIMIT ?1 OFFSET ?2",
            quote_identifier(table)
        );
        // Fetch one extra row through the limit so has_more is
        // exact without a COUNT over the whole table.
        let limit = limit.min(MAX_PAGE_ROWS);
        let page = self.query_page_capped(
            &sql,
            &[
                Param::Integer {
                    value: i64::try_from(limit + 1).unwrap_or(i64::MAX),
                },
                Param::Integer {
                    value: i64::try_from(offset).unwrap_or(i64::MAX),
                },
            ],
            0,
            limit + 1,
        )?;
        let mut rows = page.rows;
        let has_more = page.has_more || rows.len() > limit;
        // Byte-truncated only if the displayed page itself is
        // short; a full page plus the lookahead row is whole
        // even when the budget stopped the row after it.
        let truncated = page.truncated && rows.len() <= limit;
        rows.truncate(limit);
        Ok(Page {
            columns: page.columns,
            rows,
            offset,
            limit,
            has_more,
            truncated,
        })
    }

    fn run_page(
        &self,
        sql: &str,
        bound: &[rusqlite::types::Value],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        let mut statement = self.connection.prepare(sql).map_err(|error| {
            if is_authorizer_denial(&error) {
                DbError::NotReadOnly("only read-only statements are allowed".to_owned())
            } else {
                DbError::Sqlite(error)
            }
        })?;
        if !statement.readonly() {
            return Err(DbError::NotReadOnly(
                "statement would modify the database".to_owned(),
            ));
        }
        let column_count = statement.column_count();
        if column_count > MAX_COLUMNS {
            return Err(DbError::InvalidRequest(format!(
                "result has {column_count} columns, at most {MAX_COLUMNS} are shown"
            )));
        }
        let columns: Vec<String> = (0..column_count)
            .map(|index| {
                statement
                    .column_name(index)
                    .unwrap_or("")
                    .chars()
                    .take(256)
                    .collect()
            })
            .collect();
        /* The page budget bounds the previews kept, but a
         * row is materialized inside SQLite before any
         * preview is cut: 256 columns of 4 MiB is about a
         * GiB in one row. Scaling the per-value length limit
         * by the column count bounds that row by the same
         * budget. The limit is restored whatever the page
         * does, so it never leaks into a later query or a
         * write on this connection. */
        self.apply_value_limit(column_count);
        let result = Self::step_page(&mut statement, columns, bound, offset, limit);
        self.restore_value_limit();
        result
    }

    /// Scales SQLite's per-value length limit so a row of
    /// `column_count` values cannot materialize past
    /// [`MAX_PAGE_BYTES`]: one column keeps the full
    /// [`MAX_VALUE_BYTES`] allowance, 256 columns get
    /// 32 KiB each. A value past its scaled limit is refused
    /// by SQLite instead of materialized; selecting fewer
    /// columns raises the allowance again.
    pub(crate) fn apply_value_limit(&self, column_count: usize) {
        let per_value = MAX_PAGE_BYTES
            .checked_div(column_count)
            .map_or(MAX_VALUE_BYTES, |per_value| per_value.min(MAX_VALUE_BYTES));
        let per_value = i32::try_from(per_value).unwrap_or(i32::MAX);
        let _ = self
            .connection
            .set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, per_value);
    }

    /// Restores the full per-value length limit after a page
    /// or a `RETURNING` write ran under a scaled one.
    pub(crate) fn restore_value_limit(&self) {
        let full = i32::try_from(MAX_VALUE_BYTES).unwrap_or(i32::MAX);
        let _ = self
            .connection
            .set_limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH, full);
    }

    fn step_page(
        statement: &mut rusqlite::Statement<'_>,
        columns: Vec<String>,
        bound: &[rusqlite::types::Value],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        let column_count = columns.len();
        let mut rows = statement
            .query(rusqlite::params_from_iter(bound.iter()))
            .map_err(Self::map_page_error)?;

        let mut skipped = 0;
        while skipped < offset {
            match rows.next().map_err(Self::map_page_error)? {
                Some(_) => skipped += 1,
                None => {
                    return Ok(Page {
                        columns,
                        rows: Vec::new(),
                        offset,
                        limit,
                        has_more: false,
                        truncated: false,
                    })
                }
            }
        }
        // Column names count against the budget too; they are
        // capped at 256 columns of 256 characters, so they can
        // never exhaust it alone.
        let mut used: usize = columns.iter().map(|name| name.len() + 32).sum();
        let mut collected = Vec::with_capacity(limit);
        let mut has_more = false;
        let mut truncated = false;
        while let Some(row) = rows.next().map_err(Self::map_page_error)? {
            if collected.len() == limit {
                has_more = true;
                break;
            }
            let mut cells = Vec::with_capacity(column_count);
            let mut row_bytes = 32;
            let mut over_budget = false;
            for index in 0..column_count {
                let value = row.get_ref(index).map_err(Self::map_page_error)?;
                let cell = Cell::from_ref(value);
                row_bytes += cell.materialized_len();
                cells.push(cell);
                /* Stop extracting as soon as this row cannot
                 * fit: the remaining columns of a row that
                 * will be dropped are not materialized just
                 * to be measured. One row is at most
                 * MAX_COLUMNS previews, far below the budget,
                 * so the first row always fits and a truncated
                 * page is never empty. */
                if used + row_bytes > MAX_PAGE_BYTES {
                    over_budget = true;
                    break;
                }
            }
            if over_budget {
                has_more = true;
                truncated = true;
                break;
            }
            used += row_bytes;
            collected.push(cells);
        }
        Ok(Page {
            columns,
            rows: collected,
            offset,
            limit,
            has_more,
            truncated,
        })
    }

    pub(crate) const fn connection(&self) -> &Connection {
        &self.connection
    }

    pub(crate) fn arm_deadline(&self) {
        let elapsed = u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX);
        let budget = u64::try_from(self.budget.as_millis()).unwrap_or(u64::MAX);
        self.deadline_ms
            .store(elapsed.saturating_add(budget), Ordering::Relaxed);
    }

    pub(crate) fn disarm_deadline(&self) {
        self.deadline_ms.store(u64::MAX, Ordering::Relaxed);
    }

    /// Page stepping errors: a value past the scaled length
    /// limit is the page budget refusing the row, named as
    /// such instead of SQLite's bare "string or blob too
    /// big", with the remedy that raises the allowance.
    fn map_page_error(error: rusqlite::Error) -> DbError {
        let too_big = matches!(
            &error,
            rusqlite::Error::SqliteFailure(failure, _)
                if failure.code == rusqlite::ErrorCode::TooBig
        );
        if too_big {
            DbError::InvalidRequest(
                "a result value is too large for the page byte budget \
                 at this column count; select fewer or narrower columns"
                    .to_owned(),
            )
        } else {
            Self::map_step_error(error)
        }
    }

    pub(crate) fn map_step_error(error: rusqlite::Error) -> DbError {
        let interrupted = matches!(
            &error,
            rusqlite::Error::SqliteFailure(failure, _)
                if failure.code == rusqlite::ErrorCode::OperationInterrupted
        );
        if interrupted {
            DbError::TimedOut
        } else {
            DbError::Sqlite(error)
        }
    }
}

fn check_header(path: &Path) -> Result<()> {
    let mut header = [0u8; 16];
    let mut file = File::open(path)?;
    let read = file.read(&mut header)?;
    if read < header.len() || &header != b"SQLite format 3\0" {
        return Err(DbError::NotSqlite(path.to_path_buf()));
    }
    Ok(())
}

/// SQLite-internal resource caps, set once at open. These are
/// ceilings SQLite enforces during preparation and execution,
/// below the viewer's own checks.
fn apply_limits(connection: &Connection) {
    use rusqlite::limits::Limit;
    let caps = [
        // One cell value; previews truncate far below this.
        // Scaled down per page by column count, then restored.
        (
            Limit::SQLITE_LIMIT_LENGTH,
            i32::try_from(MAX_VALUE_BYTES).unwrap_or(i32::MAX),
        ),
        (Limit::SQLITE_LIMIT_SQL_LENGTH, 64 * 1024),
        (Limit::SQLITE_LIMIT_COLUMN, 512),
        (Limit::SQLITE_LIMIT_EXPR_DEPTH, 128),
        (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 64),
        (Limit::SQLITE_LIMIT_FUNCTION_ARG, 64),
        (Limit::SQLITE_LIMIT_ATTACHED, 0),
        (Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 1_024),
        (Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 256),
        (Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 8),
        (Limit::SQLITE_LIMIT_WORKER_THREADS, 0),
    ];
    for (limit, value) in caps {
        // A cap SQLite refuses to lower is not fatal: the
        // viewer-level checks still apply.
        let _ = connection.set_limit(limit, value);
    }
}

fn is_authorizer_denial(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == rusqlite::ErrorCode::AuthorizationForStatementDenied
    ) || error.to_string().contains("not authorized")
}
