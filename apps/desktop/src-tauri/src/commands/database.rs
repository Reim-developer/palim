//! Database viewer commands over `palim-db`.
//!
//! Every database is opened read-only by the core crate;
//! these commands only own the registry of open viewers and
//! translate errors for the frontend. Pages, not whole
//! tables, cross IPC. Every command runs on a blocking
//! thread, and each viewer has its own lock: a slow query
//! stalls neither the command thread nor other databases,
//! and the registry lock is never held across a query.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_db::{ColumnInfo, Page, Param, Schema, Viewer};
use serde::Serialize;
use tauri::State;

/// Most databases open at once.
const MAX_OPEN_DATABASES: usize = 16;

/// Open database viewers, keyed by stable id. Cloning the
/// state is cheap, so a command can move its clone into
/// `spawn_blocking`.
#[derive(Clone, Default)]
pub struct DatabaseState {
    viewers: Arc<Mutex<Registry>>,
}

#[derive(Default)]
struct Registry {
    by_id: BTreeMap<u64, Entry>,
    next_id: u64,
}

/// The path is immutable, so duplicate checks never need
/// the viewer's lock (which a slow query may hold).
struct Entry {
    path: PathBuf,
    viewer: Arc<Mutex<Viewer>>,
}

/// What the frontend needs to render an opened database.
#[derive(Serialize)]
pub struct DatabaseSummary {
    id: u64,
    name: String,
    path: String,
    schema: Schema,
}

fn summary(id: u64, viewer: &Viewer) -> Result<DatabaseSummary, String> {
    Ok(DatabaseSummary {
        id,
        name: viewer.path().file_name().map_or_else(
            || viewer.path().display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        ),
        path: viewer.path().display().to_string(),
        schema: viewer.schema().map_err(|error| error.to_string())?,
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
    fn viewer(&self, id: u64) -> Result<Arc<Mutex<Viewer>>, String> {
        let registry = self
            .viewers
            .lock()
            .map_err(|_| "database registry is unavailable".to_owned())?;
        registry
            .by_id
            .get(&id)
            .map(|entry| Arc::clone(&entry.viewer))
            .ok_or_else(|| format!("database {id} is not open"))
    }

    fn with_viewer<T>(
        &self,
        id: u64,
        action: impl FnOnce(&Viewer) -> Result<T, String>,
    ) -> Result<T, String> {
        let viewer = self.viewer(id)?;
        let viewer = viewer
            .lock()
            .map_err(|_| "database viewer is unavailable".to_owned())?;
        action(&viewer)
    }

    fn existing(&self, canonical: &Path) -> Result<Option<DatabaseSummary>, String> {
        let found = {
            let registry = self
                .viewers
                .lock()
                .map_err(|_| "database registry is unavailable".to_owned())?;
            registry
                .by_id
                .iter()
                .find(|(_, entry)| entry.path == canonical)
                .map(|(id, entry)| (*id, Arc::clone(&entry.viewer)))
        };
        match found {
            Some((id, viewer)) => {
                let viewer = viewer
                    .lock()
                    .map_err(|_| "database viewer is unavailable".to_owned())?;
                summary(id, &viewer).map(Some)
            }
            None => Ok(None),
        }
    }

    fn open(&self, path: &str) -> Result<DatabaseSummary, String> {
        let canonical = Path::new(path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(path));
        if let Some(existing) = self.existing(&canonical)? {
            return Ok(existing);
        }
        {
            let registry = self
                .viewers
                .lock()
                .map_err(|_| "database registry is unavailable".to_owned())?;
            if registry.by_id.len() >= MAX_OPEN_DATABASES {
                return Err(format!(
                    "at most {MAX_OPEN_DATABASES} databases can be open at once"
                ));
            }
        }
        /* The slow open runs unlocked so it cannot stall
         * queries against other databases. */
        let viewer = Viewer::open(&canonical).map_err(|error| error.to_string())?;
        /* Another open of the same path may have landed
         * while this one was opening; keep one viewer. */
        if let Some(existing) = self.existing(&canonical)? {
            return Ok(existing);
        }
        let mut registry = self
            .viewers
            .lock()
            .map_err(|_| "database registry is unavailable".to_owned())?;
        if registry.by_id.len() >= MAX_OPEN_DATABASES {
            return Err(format!(
                "at most {MAX_OPEN_DATABASES} databases can be open at once"
            ));
        }
        registry.next_id += 1;
        let id = registry.next_id;
        let result = summary(id, &viewer);
        registry.by_id.insert(
            id,
            Entry {
                path: canonical,
                viewer: Arc::new(Mutex::new(viewer)),
            },
        );
        drop(registry);
        result
    }
}

/// Opens a SQLite database read-only and returns its schema.
/// Opening an already-open path returns the existing viewer.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_open(
    state: State<'_, DatabaseState>,
    path: String,
) -> Result<DatabaseSummary, String> {
    let state = state.inner().clone();
    blocking(move || state.open(&path)).await
}

/// Re-reads the schema of an open database.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_schema(state: State<'_, DatabaseState>, id: u64) -> Result<Schema, String> {
    let state = state.inner().clone();
    blocking(move || {
        state.with_viewer(id, |viewer| {
            viewer.schema().map_err(|error| error.to_string())
        })
    })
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
        state.with_viewer(id, |viewer| {
            viewer.columns(&table).map_err(|error| error.to_string())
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
        state.with_viewer(id, |viewer| {
            viewer
                .table_page(&table, offset, limit)
                .map_err(|error| error.to_string())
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
        state.with_viewer(id, |viewer| {
            viewer
                .query_page(&sql, &params, offset, limit)
                .map_err(|error| error.to_string())
        })
    })
    .await
}

/// Closes a database viewer. Waits for a query already
/// running on it, on the blocking thread, so a closed
/// viewer is really gone when this returns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn db_close(state: State<'_, DatabaseState>, id: u64) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        let viewer = {
            let mut registry = state
                .viewers
                .lock()
                .map_err(|_| "database registry is unavailable".to_owned())?;
            registry
                .by_id
                .remove(&id)
                .map(|entry| entry.viewer)
                .ok_or_else(|| format!("database {id} is not open"))?
        };
        let _guard = viewer
            .lock()
            .map_err(|_| "database viewer is unavailable".to_owned())?;
        Ok(())
    })
    .await
}
