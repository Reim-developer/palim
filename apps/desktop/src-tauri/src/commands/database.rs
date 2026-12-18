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

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_db::{
    ColumnInfo, DbSession, Page, Param, PgConfig, PgSession, Schema, Viewer, Writable, WriteOutcome,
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
    /// Canonical paths with an open in flight. Reserving
    /// the path under the registry lock makes duplicate
    /// opens atomic: the second opener is refused by name
    /// instead of racing the first into a duplicate
    /// session.
    pending: HashSet<PathBuf>,
    next_id: u64,
}

/// One open session. Identity is immutable, so duplicate
/// checks never need the session's lock (which a slow
/// query may hold).
struct Entry {
    /// Canonical SQLite path, for duplicate detection.
    /// `None` for PostgreSQL, where two sessions to one
    /// server are legitimate.
    path: Option<PathBuf>,
    kind: &'static str,
    name: String,
    display_path: String,
    writable: bool,
    session: Arc<Mutex<Box<dyn DbSession>>>,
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
    fn registry(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.sessions
            .lock()
            .map_err(|_| "database registry is unavailable".to_owned())
    }

    /// Runs `action` on session `id`. The session is
    /// re-verified after its lock is taken: a close that
    /// landed while the action waited removes the entry,
    /// and the action then refuses instead of running on a
    /// closed session.
    fn with_session<T>(
        &self,
        id: u64,
        action: impl FnOnce(&mut dyn DbSession) -> Result<T, String>,
    ) -> Result<T, String> {
        let session = {
            let registry = self.registry()?;
            registry
                .by_id
                .get(&id)
                .map(|entry| Arc::clone(&entry.session))
                .ok_or_else(|| format!("database {id} is not open"))?
        };
        let mut locked = session
            .lock()
            .map_err(|_| "database session is unavailable".to_owned())?;
        let still_open = self.registry().is_ok_and(|registry| {
            registry
                .by_id
                .get(&id)
                .is_some_and(|entry| Arc::ptr_eq(&entry.session, &session))
        });
        if !still_open {
            return Err(format!("database {id} is not open"));
        }
        action(locked.as_mut())
    }

    fn summary(&self, id: u64) -> Result<DatabaseSummary, String> {
        let (kind, name, display_path, writable) = {
            let registry = self.registry()?;
            let entry = registry
                .by_id
                .get(&id)
                .ok_or_else(|| format!("database {id} is not open"))?;
            (
                entry.kind,
                entry.name.clone(),
                entry.display_path.clone(),
                entry.writable,
            )
        };
        let (schema, in_transaction) = self.with_session(id, |session| {
            Ok((
                session.schema().map_err(|error| error.to_string())?,
                session.in_transaction(),
            ))
        })?;
        Ok(DatabaseSummary {
            id,
            kind,
            name,
            path: display_path,
            writable,
            in_transaction,
            schema,
        })
    }

    /// Registers a session whose schema was already read:
    /// a schema failure therefore never leaves an orphan
    /// session registered behind an error the caller
    /// cannot act on.
    fn insert(
        &self,
        path: Option<PathBuf>,
        kind: &'static str,
        name: String,
        display_path: String,
        session: Box<dyn DbSession>,
        schema: Schema,
    ) -> Result<DatabaseSummary, String> {
        let writable = session.writable();
        let in_transaction = session.in_transaction();
        let mut registry = self.registry()?;
        if registry.by_id.len() >= MAX_OPEN_DATABASES {
            return Err(format!(
                "at most {MAX_OPEN_DATABASES} databases can be open at once"
            ));
        }
        registry.next_id += 1;
        let id = registry.next_id;
        registry.by_id.insert(
            id,
            Entry {
                path,
                kind,
                name: name.clone(),
                display_path: display_path.clone(),
                writable,
                session: Arc::new(Mutex::new(session)),
            },
        );
        drop(registry);
        Ok(DatabaseSummary {
            id,
            kind,
            name,
            path: display_path,
            writable,
            in_transaction,
            schema,
        })
    }

    fn open_sqlite(&self, path: &str, writable: bool) -> Result<DatabaseSummary, String> {
        let canonical = Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(path));
        /* Reserve the path atomically with the duplicate
         * check, then open unlocked so a slow open cannot
         * stall other databases. */
        {
            let mut registry = self.registry()?;
            if let Some((id, existing_writable)) = registry
                .by_id
                .iter()
                .find(|(_, entry)| entry.path.as_deref() == Some(canonical.as_path()))
                .map(|(id, entry)| (*id, entry.writable))
            {
                drop(registry);
                if existing_writable == writable {
                    return self.summary(id);
                }
                return Err(format!(
                    "{} is already open {}; close it before reopening {}",
                    canonical.display(),
                    if existing_writable {
                        "writable"
                    } else {
                        "read-only"
                    },
                    if writable { "writable" } else { "read-only" }
                ));
            }
            if !registry.pending.insert(canonical.clone()) {
                return Err(format!("{} is already being opened", canonical.display()));
            }
        }
        let opened = (|| {
            let mut session: Box<dyn DbSession> = if writable {
                Box::new(Writable::open(&canonical).map_err(|error| error.to_string())?)
            } else {
                Box::new(Viewer::open(&canonical).map_err(|error| error.to_string())?)
            };
            let schema = session.schema().map_err(|error| error.to_string())?;
            Ok::<_, String>((session, schema))
        })();
        if let Ok(mut registry) = self.registry() {
            registry.pending.remove(&canonical);
        }
        let (session, schema) = opened?;
        self.insert(
            Some(canonical.clone()),
            "sqlite",
            file_name(&canonical),
            canonical.display().to_string(),
            session,
            schema,
        )
    }

    fn connect_postgres(&self, config: PgConfig) -> Result<DatabaseSummary, String> {
        let mut session = PgSession::connect(config).map_err(|error| error.to_string())?;
        let name = session.database().to_owned();
        let display_path = format!(
            "{}@{}/{}",
            session.user(),
            session.host(),
            session.database()
        );
        let schema = session.schema().map_err(|error| error.to_string())?;
        self.insert(
            None,
            "postgres",
            name,
            display_path,
            Box::new(session),
            schema,
        )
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
    blocking(move || state.connect_postgres(config)).await
}

/// Re-reads the schema of an open database.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_schema(state: State<'_, DatabaseState>, id: u64) -> Result<Schema, String> {
    let state = state.inner().clone();
    blocking(move || state.with_session(id, |session| session.schema().map_err(|e| e.to_string())))
        .await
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
    blocking(move || {
        state.with_session(id, |session| {
            session.columns(&table).map_err(|e| e.to_string())
        })
    })
    .await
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
    blocking(move || {
        state.with_session(id, |session| {
            session
                .table_page(&table, offset, limit)
                .map_err(|e| e.to_string())
        })
    })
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
            session
                .query_page(&sql, &params, offset, limit)
                .map_err(|e| e.to_string())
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
    blocking(move || {
        state.with_session(id, |session| {
            session.execute(&sql, &params).map_err(|e| e.to_string())
        })
    })
    .await
}

/// Begins an explicit transaction; returns the summary so
/// the panel shows the state from the backend, once.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_begin(state: State<'_, DatabaseState>, id: u64) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.with_session(id, |session| session.begin().map_err(|e| e.to_string()))?;
        state.summary(id)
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
        state.with_session(id, |session| session.commit().map_err(|e| e.to_string()))?;
        state.summary(id)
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
        state.with_session(id, |session| session.rollback().map_err(|e| e.to_string()))?;
        state.summary(id)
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
