//! Database session commands over `palim-db`.
//!
//! Read-only is the default: a SQLite file opens as a
//! viewer unless the caller explicitly opens it writable,
//! and a PostgreSQL connection is read-only unless its
//! config explicitly requests write access. These commands
//! own the registry of open sessions and translate errors
//! for the frontend; pages, not whole tables, cross IPC.
//! Every command runs on a blocking thread, and each
//! session has its own lock: a slow query stalls neither
//! the command thread nor other databases, and the registry
//! lock is never held across a query. Passwords arrive in
//! the connect config, live only in the session, and are
//! never returned or stored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_db::{
    ColumnInfo, Page, Param, PgConfig, PgSession, Schema, Viewer, Writable, WriteOutcome,
};
use serde::Serialize;
use tauri::State;

/// Most databases open at once.
const MAX_OPEN_DATABASES: usize = 16;

/// Open database sessions, keyed by stable id. Cloning the
/// state is cheap, so a command can move its clone into
/// `spawn_blocking`.
#[derive(Clone, Default)]
pub struct DatabaseState {
    sessions: Arc<Mutex<Registry>>,
}

#[derive(Default)]
struct Registry {
    by_id: BTreeMap<u64, Entry>,
    next_id: u64,
}

/// The identity is immutable, so duplicate checks never need
/// the session's lock (which a slow query may hold).
struct Entry {
    /// Canonical SQLite path, for duplicate detection.
    /// `None` for PostgreSQL, where two sessions to one
    /// server are legitimate.
    path: Option<PathBuf>,
    session: Arc<Mutex<Session>>,
}

/// One open session in one explicit mode.
enum Session {
    SqliteViewer(Viewer),
    SqliteWritable(Writable),
    Postgres(PgSession),
}

impl Session {
    const fn kind(&self) -> &'static str {
        match self {
            Self::SqliteViewer(_) | Self::SqliteWritable(_) => "sqlite",
            Self::Postgres(_) => "postgres",
        }
    }

    const fn writable(&self) -> bool {
        match self {
            Self::SqliteViewer(_) => false,
            Self::SqliteWritable(_) => true,
            Self::Postgres(session) => session.writable(),
        }
    }

    const fn in_transaction(&self) -> bool {
        match self {
            Self::SqliteViewer(_) => false,
            Self::SqliteWritable(session) => session.in_transaction(),
            Self::Postgres(session) => session.in_transaction(),
        }
    }

    fn name(&self) -> String {
        match self {
            Self::SqliteViewer(viewer) => file_name(viewer.path()),
            Self::SqliteWritable(session) => file_name(session.path()),
            Self::Postgres(session) => session.database().to_owned(),
        }
    }

    fn display_path(&self) -> String {
        match self {
            Self::SqliteViewer(viewer) => viewer.path().display().to_string(),
            Self::SqliteWritable(session) => session.path().display().to_string(),
            Self::Postgres(session) => format!(
                "{}@{}/{}",
                session.user(),
                session.host(),
                session.database()
            ),
        }
    }

    fn schema(&mut self) -> Result<Schema, String> {
        match self {
            Self::SqliteViewer(viewer) => viewer.schema(),
            Self::SqliteWritable(session) => session.schema(),
            Self::Postgres(session) => session.schema(),
        }
        .map_err(|error| error.to_string())
    }

    fn columns(&mut self, table: &str) -> Result<Vec<ColumnInfo>, String> {
        match self {
            Self::SqliteViewer(viewer) => viewer.columns(table),
            Self::SqliteWritable(session) => session.columns(table),
            Self::Postgres(session) => session.columns(table),
        }
        .map_err(|error| error.to_string())
    }

    fn table_page(&mut self, table: &str, offset: usize, limit: usize) -> Result<Page, String> {
        match self {
            Self::SqliteViewer(viewer) => viewer.table_page(table, offset, limit),
            Self::SqliteWritable(session) => session.table_page(table, offset, limit),
            Self::Postgres(session) => session.table_page(table, offset, limit),
        }
        .map_err(|error| error.to_string())
    }

    fn query_page(
        &mut self,
        sql: &str,
        params: &[Param],
        offset: usize,
        limit: usize,
    ) -> Result<Page, String> {
        match self {
            Self::SqliteViewer(viewer) => viewer.query_page(sql, params, offset, limit),
            Self::SqliteWritable(session) => session.query_page(sql, params, offset, limit),
            Self::Postgres(session) => session.query_page(sql, params, offset, limit),
        }
        .map_err(|error| error.to_string())
    }

    fn execute(&mut self, sql: &str, params: &[Param]) -> Result<WriteOutcome, String> {
        match self {
            Self::SqliteViewer(_) => {
                Err("this database is open read-only; reopen it writable to modify it".to_owned())
            }
            Self::SqliteWritable(session) => {
                session.execute(sql, params).map_err(|e| e.to_string())
            }
            Self::Postgres(session) => session.execute(sql, params).map_err(|e| e.to_string()),
        }
    }

    fn begin(&mut self) -> Result<(), String> {
        match self {
            Self::SqliteViewer(_) => {
                Err("this database is open read-only; it has no transactions".to_owned())
            }
            Self::SqliteWritable(session) => session.begin().map_err(|e| e.to_string()),
            Self::Postgres(session) => session.begin().map_err(|e| e.to_string()),
        }
    }

    fn commit(&mut self) -> Result<(), String> {
        match self {
            Self::SqliteViewer(_) => {
                Err("this database is open read-only; it has no transactions".to_owned())
            }
            Self::SqliteWritable(session) => session.commit().map_err(|e| e.to_string()),
            Self::Postgres(session) => session.commit().map_err(|e| e.to_string()),
        }
    }

    fn rollback(&mut self) -> Result<(), String> {
        match self {
            Self::SqliteViewer(_) => {
                Err("this database is open read-only; it has no transactions".to_owned())
            }
            Self::SqliteWritable(session) => session.rollback().map_err(|e| e.to_string()),
            Self::Postgres(session) => session.rollback().map_err(|e| e.to_string()),
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// What the frontend needs to render an opened database.
#[derive(Serialize)]
pub struct DatabaseSummary {
    id: u64,
    /// `sqlite` or `postgres`.
    kind: &'static str,
    name: String,
    /// File path, or `user@host/database`. Never a password.
    path: String,
    writable: bool,
    in_transaction: bool,
    schema: Schema,
}

fn summary(id: u64, session: &mut Session) -> Result<DatabaseSummary, String> {
    Ok(DatabaseSummary {
        id,
        kind: session.kind(),
        name: session.name(),
        path: session.display_path(),
        writable: session.writable(),
        in_transaction: session.in_transaction(),
        schema: session.schema()?,
    })
}

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

impl DatabaseState {
    fn session(&self, id: u64) -> Result<Arc<Mutex<Session>>, String> {
        let registry = self
            .sessions
            .lock()
            .map_err(|_| "database registry is unavailable".to_owned())?;
        registry
            .by_id
            .get(&id)
            .map(|entry| Arc::clone(&entry.session))
            .ok_or_else(|| format!("database {id} is not open"))
    }

    fn with_session<T>(
        &self,
        id: u64,
        action: impl FnOnce(&mut Session) -> Result<T, String>,
    ) -> Result<T, String> {
        let session = self.session(id)?;
        let mut session = session
            .lock()
            .map_err(|_| "database session is unavailable".to_owned())?;
        action(&mut session)
    }

    fn existing(&self, canonical: &Path) -> Result<Option<DatabaseSummary>, String> {
        let found = {
            let registry = self
                .sessions
                .lock()
                .map_err(|_| "database registry is unavailable".to_owned())?;
            registry
                .by_id
                .iter()
                .find(|(_, entry)| entry.path.as_deref() == Some(canonical))
                .map(|(id, entry)| (*id, Arc::clone(&entry.session)))
        };
        match found {
            Some((id, session)) => {
                let mut session = session
                    .lock()
                    .map_err(|_| "database session is unavailable".to_owned())?;
                summary(id, &mut session).map(Some)
            }
            None => Ok(None),
        }
    }

    fn insert(&self, path: Option<PathBuf>, session: Session) -> Result<DatabaseSummary, String> {
        let mut registry = self
            .sessions
            .lock()
            .map_err(|_| "database registry is unavailable".to_owned())?;
        if registry.by_id.len() >= MAX_OPEN_DATABASES {
            return Err(format!(
                "at most {MAX_OPEN_DATABASES} databases can be open at once"
            ));
        }
        registry.next_id += 1;
        let id = registry.next_id;
        let session = Arc::new(Mutex::new(session));
        registry.by_id.insert(
            id,
            Entry {
                path,
                session: Arc::clone(&session),
            },
        );
        drop(registry);
        let mut session = session
            .lock()
            .map_err(|_| "database session is unavailable".to_owned())?;
        summary(id, &mut session)
    }

    fn open_sqlite(&self, path: &str, writable: bool) -> Result<DatabaseSummary, String> {
        let canonical = Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(path));
        if let Some(existing) = self.existing(&canonical)? {
            if existing.writable == writable {
                return Ok(existing);
            }
            return Err(format!(
                "{} is already open {}; close it before reopening {}",
                canonical.display(),
                if existing.writable {
                    "writable"
                } else {
                    "read-only"
                },
                if writable { "writable" } else { "read-only" }
            ));
        }
        /* The slow open runs unlocked so it cannot stall
         * queries against other databases. */
        let session = if writable {
            Session::SqliteWritable(Writable::open(&canonical).map_err(|error| error.to_string())?)
        } else {
            Session::SqliteViewer(Viewer::open(&canonical).map_err(|error| error.to_string())?)
        };
        if let Some(existing) = self.existing(&canonical)? {
            if existing.writable == writable {
                return Ok(existing);
            }
            return Err(format!(
                "{} is already open in the other mode; close it first",
                canonical.display()
            ));
        }
        self.insert(Some(canonical), session)
    }
}

/// Opens a SQLite database read-only and returns its schema.
/// Opening an already-open path in the same mode returns
/// the existing session.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_open(
    state: State<'_, DatabaseState>,
    path: String,
) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || state.open_sqlite(&path, false)).await
}

/// Opens a SQLite database writable, explicitly. The file
/// must already exist; opening never creates one.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_open_writable(
    state: State<'_, DatabaseState>,
    path: String,
) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || state.open_sqlite(&path, true)).await
}

/// Connects to PostgreSQL with explicit config. The
/// password lives only in the session.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_connect_postgres(
    state: State<'_, DatabaseState>,
    config: PgConfig,
) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        let session = PgSession::connect(config).map_err(|error| error.to_string())?;
        state.insert(None, Session::Postgres(session))
    })
    .await
}

/// Re-reads the schema of an open database.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_schema(state: State<'_, DatabaseState>, id: u64) -> Result<Schema, String> {
    let state = state.inner().clone();
    blocking(move || state.with_session(id, Session::schema)).await
}

/// Columns of one table or view.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_columns(
    state: State<'_, DatabaseState>,
    id: u64,
    table: String,
) -> Result<Vec<ColumnInfo>, String> {
    let state = state.inner().clone();
    blocking(move || state.with_session(id, |session| session.columns(&table))).await
}

/// One page of a table or view.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_table_page(
    state: State<'_, DatabaseState>,
    id: u64,
    table: String,
    offset: usize,
    limit: usize,
) -> Result<Page, String> {
    let state = state.inner().clone();
    blocking(move || state.with_session(id, |session| session.table_page(&table, offset, limit)))
        .await
}

/// One page of a read-only query with bound parameters.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_query(
    state: State<'_, DatabaseState>,
    id: u64,
    sql: String,
    params: Vec<Param>,
    offset: usize,
    limit: usize,
) -> Result<Page, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.with_session(id, |session| {
            session.query_page(&sql, &params, offset, limit)
        })
    })
    .await
}

/// Executes one write statement in a writable session.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_execute(
    state: State<'_, DatabaseState>,
    id: u64,
    sql: String,
    params: Vec<Param>,
) -> Result<WriteOutcome, String> {
    let state = state.inner().clone();
    blocking(move || state.with_session(id, |session| session.execute(&sql, &params))).await
}

/// Begins an explicit transaction; returns the summary so
/// the panel shows the state from the backend, once.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_begin(state: State<'_, DatabaseState>, id: u64) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.with_session(id, |session| {
            session.begin()?;
            summary(id, session)
        })
    })
    .await
}

/// Commits the open transaction.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_commit(
    state: State<'_, DatabaseState>,
    id: u64,
) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.with_session(id, |session| {
            session.commit()?;
            summary(id, session)
        })
    })
    .await
}

/// Rolls the open transaction back.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_rollback(
    state: State<'_, DatabaseState>,
    id: u64,
) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.with_session(id, |session| {
            session.rollback()?;
            summary(id, session)
        })
    })
    .await
}

/// Closes a database session. Waits for a query already
/// running on it, on the blocking thread, so a closed
/// session is really gone when this returns. An open
/// transaction rolls back on drop.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_close(state: State<'_, DatabaseState>, id: u64) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        let session = {
            let mut registry = state
                .sessions
                .lock()
                .map_err(|_| "database registry is unavailable".to_owned())?;
            registry
                .by_id
                .remove(&id)
                .map(|entry| entry.session)
                .ok_or_else(|| format!("database {id} is not open"))?
        };
        let _guard = session
            .lock()
            .map_err(|_| "database session is unavailable".to_owned())?;
        Ok(())
    })
    .await
}
