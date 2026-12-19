//! PostgreSQL sessions over the `postgres` client.
//!
//! Connection is explicit configuration, never a connection
//! string parsed behind the caller's back and never a
//! stored credential: the password, when given, lives only
//! in the config the caller built and in the client, is
//! redacted from `Debug`, and is never written anywhere.
//! TLS is required unless the caller explicitly disables
//! it, and there is no insecure-TLS mode: a server whose
//! certificate cannot be verified is refused, not trusted.
//!
//! Read-only is the default and is enforced by the server
//! (`default_transaction_read_only`), not only by this
//! client. Write access is an explicit config choice, and
//! even then transaction control stays in explicit API
//! calls, as in the SQLite write session.

use std::fmt;
use std::time::Duration;

/* RowIter implements the fallible-iterator version postgres
 * itself depends on; taking the trait through its re-export
 * keeps the two from drifting apart. */
use postgres::fallible_iterator::FallibleIterator as _;
use postgres::types::ToSql;
use postgres::{Client, Config, NoTls};
use serde::{Deserialize, Serialize};

use crate::guard;
use crate::postgres_types;
use crate::schema::quote_identifier;
use crate::viewer::{DEFAULT_QUERY_BUDGET, MAX_COLUMNS, MAX_PAGE_BYTES, MAX_PAGE_ROWS, MAX_PARAMS};
use crate::writable::WriteOutcome;
use crate::{ColumnInfo, DbError, Page, Param, Result, Schema, SchemaObject};

/// How the connection is encrypted. There is deliberately
/// no "prefer" or "insecure" mode: either TLS with verified
/// certificates, or an explicit decision to go without.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PgSslMode {
    /// TLS required, certificate verified against the
    /// Mozilla root store, hostname checked.
    #[default]
    Require,
    /// No TLS. For a local development server only; the
    /// caller chooses this explicitly.
    Disable,
}

/// Explicit PostgreSQL connection configuration.
#[derive(Clone, Deserialize, Serialize)]
pub struct PgConfig {
    /// Server host name or address.
    pub host: String,
    /// Server port.
    pub port: u16,
    /// Database name.
    pub database: String,
    /// User name.
    pub user: String,
    /// Password, when the server asks for one. Held only in
    /// memory; never stored or logged by this crate.
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
    /// TLS mode; required unless explicitly disabled.
    #[serde(default)]
    pub ssl_mode: PgSslMode,
    /// Whether this session may write. `false` (the default)
    /// makes the server itself refuse writes.
    #[serde(default)]
    pub writable: bool,
}

impl fmt::Debug for PgConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("ssl_mode", &self.ssl_mode)
            .field("writable", &self.writable)
            .finish()
    }
}

impl PgConfig {
    fn validate(&self) -> Result<()> {
        let field = |name: &str, value: &str, max: usize| -> Result<()> {
            if value.is_empty()
                || value.len() > max
                || value.chars().any(|c| c.is_control() || c.is_whitespace())
            {
                Err(DbError::InvalidRequest(format!(
                    "{name} must be 1-{max} characters without whitespace"
                )))
            } else {
                Ok(())
            }
        };
        field("host", &self.host, 255)?;
        field("database", &self.database, 128)?;
        field("user", &self.user, 128)?;
        if self.port == 0 {
            return Err(DbError::InvalidRequest("port must not be 0".to_owned()));
        }
        Ok(())
    }
}

/// One connected PostgreSQL session.
pub struct PgSession {
    client: Client,
    host: String,
    database: String,
    user: String,
    writable: bool,
    in_transaction: bool,
    budget: Duration,
}

impl PgSession {
    /// Connects with the default statement budget.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::InvalidRequest`] for a malformed
    /// config and [`DbError::Server`] when the server
    /// refuses the connection, authentication, or TLS.
    pub fn connect(config: PgConfig) -> Result<Self> {
        Self::connect_with_budget(config, DEFAULT_QUERY_BUDGET)
    }

    /// Connects with a caller-chosen statement budget,
    /// enforced by the server's `statement_timeout`.
    ///
    /// # Errors
    ///
    /// As [`PgSession::connect`].
    pub fn connect_with_budget(config: PgConfig, budget: Duration) -> Result<Self> {
        config.validate()?;
        let timeout_ms = statement_timeout_ms(budget)?;
        let mut client_config = Config::new();
        client_config
            .host(&config.host)
            .port(config.port)
            .dbname(&config.database)
            .user(&config.user)
            .application_name("palim")
            .connect_timeout(Duration::from_secs(10))
            .options(&format!(
                "-c statement_timeout={} -c default_transaction_read_only={}",
                timeout_ms,
                if config.writable { "off" } else { "on" }
            ));
        if let Some(password) = &config.password {
            client_config.password(password);
        }
        let client = match config.ssl_mode {
            PgSslMode::Disable => client_config.connect(NoTls),
            PgSslMode::Require => {
                let roots = rustls::RootCertStore {
                    roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
                };
                /* The ring provider is deprecated upstream
                 * for lacking post-quantum key exchange; it
                 * is the pure-Rust provider and TLS 1.3 with
                 * classical exchange is the explicit trade. */
                #[allow(deprecated)]
                let tls_config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .map_err(|error| DbError::Server(error.to_string()))?
                .with_root_certificates(roots)
                .with_no_client_auth();
                let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls_config);
                client_config.connect(tls)
            }
        }
        .map_err(|error| server_error(&error))?;
        Ok(Self {
            client,
            host: config.host,
            database: config.database,
            user: config.user,
            writable: config.writable,
            in_transaction: false,
            budget,
        })
    }

    /// Host this session connected to.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Database this session connected to.
    #[must_use]
    pub fn database(&self) -> &str {
        &self.database
    }

    /// User this session connected as.
    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Whether this session may write.
    #[must_use]
    pub const fn writable(&self) -> bool {
        self.writable
    }

    /// Whether an explicit transaction is open.
    #[must_use]
    pub const fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    /// Tables and views outside the system schemas, named
    /// `schema.table` so paging can address them exactly.
    ///
    /// # Errors
    ///
    /// Returns a server error when the catalog cannot be
    /// read.
    pub fn schema(&mut self) -> Result<Schema> {
        let page = self.query_page(
            "SELECT n.nspname, c.relname, c.relkind::text, \
                    CASE WHEN c.relkind IN ('v', 'm') \
                         THEN pg_get_viewdef(c.oid) END \
             FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE c.relkind IN ('r', 'p', 'v', 'm') \
               AND n.nspname NOT IN ('pg_catalog', 'information_schema', 'pg_toast') \
             ORDER BY n.nspname, c.relname",
            &[],
            0,
            crate::MAX_SCHEMA_OBJECTS,
        )?;
        let mut schema = Schema {
            truncated: page.has_more || page.truncated,
            ..Schema::default()
        };
        for row in page.rows {
            let text = |index: usize| match &row[index] {
                crate::Cell::Text { value, .. } => Some(value.clone()),
                _ => None,
            };
            let (Some(namespace), Some(name), Some(kind)) = (text(0), text(1), text(2)) else {
                continue;
            };
            let (sql, sql_truncated) = match &row[3] {
                crate::Cell::Text {
                    value, truncated, ..
                } => (Some(value.clone()), *truncated),
                _ => (None, false),
            };
            let object = SchemaObject {
                kind: if kind == "v" || kind == "m" {
                    "view".to_owned()
                } else {
                    "table".to_owned()
                },
                name: format!("{namespace}.{name}"),
                table_name: name,
                sql,
                sql_truncated,
            };
            if object.kind == "view" {
                schema.views.push(object);
            } else {
                schema.tables.push(object);
            }
        }
        Ok(schema)
    }

    /// Columns of one `schema.table` from the catalog.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::InvalidRequest`] when the name is
    /// not `schema.table` or no such relation exists.
    pub fn columns(&mut self, qualified: &str) -> Result<Vec<ColumnInfo>> {
        let (namespace, table) = split_qualified(qualified)?;
        let page = self.query_page(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod), \
                    a.attnotnull, pg_get_expr(d.adbin, d.adrelid), \
                    COALESCE(pk.position, 0) \
             FROM pg_catalog.pg_attribute a \
             JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_catalog.pg_attrdef d \
               ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             LEFT JOIN LATERAL ( \
               SELECT array_position(i.indkey::int2[], a.attnum) AS position \
               FROM pg_catalog.pg_index i \
               WHERE i.indrelid = c.oid AND i.indisprimary \
             ) pk ON true \
             WHERE n.nspname = $1 AND c.relname = $2 \
               AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            &[
                Param::Text {
                    value: namespace.to_owned(),
                },
                Param::Text {
                    value: table.to_owned(),
                },
            ],
            0,
            MAX_COLUMNS,
        )?;
        if page.rows.is_empty() {
            return Err(DbError::InvalidRequest(format!(
                "no table or view named {qualified}"
            )));
        }
        Ok(page
            .rows
            .iter()
            .map(|row| {
                let text = |index: usize| match &row[index] {
                    crate::Cell::Text { value, .. } => Some(value.clone()),
                    _ => None,
                };
                ColumnInfo {
                    name: text(0).unwrap_or_default(),
                    declared_type: text(1).unwrap_or_default(),
                    not_null: matches!(&row[2], crate::Cell::Text { value, .. } if value == "true"),
                    default_value: text(3),
                    primary_key_position: match &row[4] {
                        crate::Cell::Integer { value } => *value,
                        _ => 0,
                    },
                }
            })
            .collect())
    }

    /// One page of a `schema.table`, in storage order.
    ///
    /// # Errors
    ///
    /// As [`PgSession::columns`] and [`PgSession::query_page`].
    pub fn table_page(&mut self, qualified: &str, offset: usize, limit: usize) -> Result<Page> {
        if limit == 0 {
            return Err(DbError::InvalidRequest(
                "page limit must be at least 1".to_owned(),
            ));
        }
        let (namespace, table) = split_qualified(qualified)?;
        let _ = self.columns(qualified)?;
        let sql = format!(
            "SELECT * FROM {}.{} LIMIT $1 OFFSET $2",
            quote_identifier(namespace),
            quote_identifier(table)
        );
        let limit = limit.min(MAX_PAGE_ROWS);
        let mut page = self.query_page(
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
        let has_more = page.has_more || page.rows.len() > limit;
        let truncated = page.truncated && page.rows.len() <= limit;
        page.rows.truncate(limit);
        page.offset = offset;
        page.limit = limit;
        page.has_more = has_more;
        page.truncated = truncated;
        Ok(page)
    }

    /// One page of a single read statement with bound
    /// parameters (`$1`, `$2`, ...). Rows stream through a
    /// portal iterator; only the page is materialized.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::NotReadOnly`] for multi-statement
    /// input, a server error for malformed SQL or a column
    /// type Palim cannot display, and a timeout error when
    /// the server cancels past the statement budget.
    pub fn query_page(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
        guard::check_read_statement(sql)?;
        /* Server-side enforcement, not only classification:
         * outside an explicit transaction the query runs in
         * a read-only transaction with the statement timeout
         * re-asserted locally, so a statement that slipped
         * past the classifier still cannot write, and no
         * earlier statement can have loosened either setting
         * for this one. Inside an explicit transaction the
         * timeout is re-asserted the same way; the
         * classifier is what keeps writes out there, since
         * the transaction may legitimately hold them. */
        if self.in_transaction {
            self.reassert_timeout()?;
            return self.query_page_inner(sql, params, offset, limit);
        }
        self.client
            .batch_execute("BEGIN TRANSACTION READ ONLY")
            .map_err(|error| server_error(&error))?;
        let result = self
            .reassert_timeout()
            .and_then(|()| self.query_page_inner(sql, params, offset, limit));
        let ending = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
        match self.client.batch_execute(ending) {
            Ok(()) => result,
            Err(error) => Err(server_error(&error)),
        }
    }

    fn reassert_timeout(&mut self) -> Result<()> {
        self.client
            .batch_execute(&format!(
                "SET LOCAL statement_timeout = {}",
                statement_timeout_ms(self.budget)?
            ))
            .map_err(|error| server_error(&error))
    }

    fn query_page_inner(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page> {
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
        let statement = self
            .client
            .prepare(sql)
            .map_err(|error| server_error(&error))?;
        if statement.columns().len() > MAX_COLUMNS {
            return Err(DbError::InvalidRequest(format!(
                "result has {} columns, at most {MAX_COLUMNS} are shown",
                statement.columns().len()
            )));
        }
        let columns: Vec<String> = statement
            .columns()
            .iter()
            .map(|column| column.name().chars().take(256).collect())
            .collect();
        let bound = postgres_types::bind(statement.params(), params)?;
        let refs: Vec<&(dyn ToSql + Sync)> =
            bound.iter().map(std::convert::AsRef::as_ref).collect();
        let mut rows = self
            .client
            .query_raw(&statement, refs)
            .map_err(|error| server_error(&error))?;
        let mut skipped = 0;
        while skipped < offset {
            match rows.next().map_err(|error| server_error(&error))? {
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
        let mut used: usize = columns.iter().map(|name| name.len() + 32).sum();
        let mut collected = Vec::with_capacity(limit);
        let mut has_more = false;
        let mut truncated = false;
        while let Some(row) = rows.next().map_err(|error| server_error(&error))? {
            if collected.len() == limit {
                has_more = true;
                break;
            }
            let mut cells = Vec::with_capacity(columns.len());
            let mut row_bytes = 32;
            let mut over_budget = false;
            for index in 0..columns.len() {
                let cell = postgres_types::cell(&row, index)?;
                row_bytes += cell.materialized_len();
                cells.push(cell);
                /* Stop converting as soon as this row cannot
                 * fit, as the SQLite page does. */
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

    /// Executes one write statement. Only a session opened
    /// with `writable: true` may call this; a read-only
    /// session is refused here and by the server.
    ///
    /// # Errors
    ///
    /// As the SQLite write session: transaction control and
    /// other refused classes never run.
    pub fn execute(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome> {
        if !self.writable {
            return Err(DbError::StatementRejected(
                "this session is read-only; reconnect with write access to modify data".to_owned(),
            ));
        }
        guard::check_write_statement(sql)?;
        if self.in_transaction {
            self.reassert_timeout()?;
            return self.execute_inner(sql, params);
        }
        /* One statement, one transaction, timeout asserted
         * inside it: nothing a previous statement did to
         * session settings carries into this write. */
        self.client
            .batch_execute("BEGIN")
            .map_err(|error| server_error(&error))?;
        let result = self
            .reassert_timeout()
            .and_then(|()| self.execute_inner(sql, params));
        let ending = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
        match self.client.batch_execute(ending) {
            Ok(()) => result,
            Err(error) => Err(server_error(&error)),
        }
    }

    fn execute_inner(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome> {
        if params.len() > MAX_PARAMS {
            return Err(DbError::InvalidRequest(format!(
                "at most {MAX_PARAMS} parameters"
            )));
        }
        let statement = self
            .client
            .prepare(sql)
            .map_err(|error| server_error(&error))?;
        let bound = postgres_types::bind(statement.params(), params)?;
        let refs: Vec<&(dyn ToSql + Sync)> =
            bound.iter().map(std::convert::AsRef::as_ref).collect();
        let rows_affected = self
            .client
            .execute(&statement, &refs[..])
            .map_err(|error| server_error(&error))?;
        Ok(WriteOutcome {
            rows_affected,
            last_insert_rowid: 0,
            in_transaction: self.in_transaction,
        })
    }

    /// Begins an explicit transaction.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] when one is
    /// already open.
    pub fn begin(&mut self) -> Result<()> {
        if self.in_transaction {
            return Err(DbError::StatementRejected(
                "a transaction is already open".to_owned(),
            ));
        }
        self.client
            .batch_execute("BEGIN")
            .map_err(|error| server_error(&error))?;
        self.in_transaction = true;
        Ok(())
    }

    /// Commits the open transaction.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] when none is
    /// open. A transaction the server aborted (for example
    /// after a failed statement) commits as a rollback; that
    /// is PostgreSQL semantics and is not hidden.
    pub fn commit(&mut self) -> Result<()> {
        if !self.in_transaction {
            return Err(DbError::StatementRejected(
                "no transaction is open".to_owned(),
            ));
        }
        self.client
            .batch_execute("COMMIT")
            .map_err(|error| server_error(&error))?;
        self.in_transaction = false;
        Ok(())
    }

    /// Rolls the open transaction back.
    ///
    /// # Errors
    ///
    /// Returns [`DbError::StatementRejected`] when none is
    /// open.
    pub fn rollback(&mut self) -> Result<()> {
        if !self.in_transaction {
            return Err(DbError::StatementRejected(
                "no transaction is open".to_owned(),
            ));
        }
        self.client
            .batch_execute("ROLLBACK")
            .map_err(|error| server_error(&error))?;
        self.in_transaction = false;
        Ok(())
    }
}

impl Drop for PgSession {
    fn drop(&mut self) {
        if self.in_transaction {
            let _ = self.client.batch_execute("ROLLBACK");
        }
    }
}

/// The budget as a `statement_timeout` in milliseconds.
/// A budget under 1 ms is refused, never truncated:
/// truncating it would spell `statement_timeout = 0`,
/// which PostgreSQL reads as no timeout at all -- the
/// strictest budget becoming the loosest. At or above
/// 1 ms truncation only tightens the budget.
fn statement_timeout_ms(budget: Duration) -> Result<u128> {
    if budget < Duration::from_millis(1) || budget > Duration::from_secs(60) {
        return Err(DbError::InvalidRequest(
            "statement budget must be between 1ms and 60s".to_owned(),
        ));
    }
    Ok(budget.as_millis())
}

fn split_qualified(qualified: &str) -> Result<(&str, &str)> {
    let Some((namespace, table)) = qualified.split_once('.') else {
        return Err(DbError::InvalidRequest(format!(
            "{qualified:?} is not a schema.table name"
        )));
    };
    if namespace.is_empty() || table.is_empty() || table.contains('.') {
        return Err(DbError::InvalidRequest(format!(
            "{qualified:?} is not a schema.table name"
        )));
    }
    Ok((namespace, table))
}

/// Server errors become one user-safe line: the server's
/// message and SQLSTATE, never the config or password.
fn server_error(error: &postgres::Error) -> DbError {
    if let Some(db) = error.as_db_error() {
        if db.code() == &postgres::error::SqlState::QUERY_CANCELED {
            return DbError::TimedOut;
        }
        DbError::Server(format!("{} ({})", db.message(), db.code().code()))
    } else {
        DbError::Server(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{split_qualified, statement_timeout_ms, PgConfig, PgSslMode};

    fn config() -> PgConfig {
        PgConfig {
            host: "db.example.com".to_owned(),
            port: 5432,
            database: "app".to_owned(),
            user: "reader".to_owned(),
            password: Some("secret-value".to_owned()),
            ssl_mode: PgSslMode::Require,
            writable: false,
        }
    }

    #[test]
    fn password_is_redacted_and_never_serialized() {
        let config = config();
        assert!(!format!("{config:?}").contains("secret-value"));
        let json = serde_json::to_string(&config).unwrap();
        assert!(!json.contains("secret-value"), "{json}");
        assert!(!json.contains("password"), "{json}");
    }

    #[test]
    fn config_validation_refuses_whitespace_and_empty_fields() {
        assert!(config().validate().is_ok());
        for mutate in [
            |c: &mut PgConfig| c.host = "a b".to_owned(),
            |c: &mut PgConfig| c.database = String::new(),
            |c: &mut PgConfig| c.user = "x\ny".to_owned(),
            |c: &mut PgConfig| c.port = 0,
        ] {
            let mut bad = config();
            mutate(&mut bad);
            assert!(bad.validate().is_err());
        }
    }

    #[test]
    fn sub_millisecond_budget_never_becomes_zero_timeout() {
        for budget in [Duration::ZERO, Duration::from_micros(500)] {
            assert!(statement_timeout_ms(budget).is_err(), "{budget:?}");
        }
        assert_eq!(statement_timeout_ms(Duration::from_millis(1)).unwrap(), 1);
        assert!(statement_timeout_ms(Duration::from_secs(61)).is_err());
    }

    #[test]
    fn qualified_names_split_exactly_once() {
        assert_eq!(
            split_qualified("public.notes").unwrap(),
            ("public", "notes")
        );
        for bad in ["notes", ".notes", "public.", "a.b.c", ""] {
            assert!(split_qualified(bad).is_err(), "{bad}");
        }
    }
}
