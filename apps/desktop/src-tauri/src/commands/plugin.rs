//! Plugin commands over `palim-plugin`.
//!
//! Loading takes a plugin directory (holding `manifest.json`
//! and the entry module it names) plus the capabilities the
//! user explicitly grants. Nothing is granted by default,
//! and the entry path must stay inside the directory after
//! canonicalization, which is what stops symlink escapes.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_plugin::{
    Capability, CapabilitySet, Manifest, Plugin, PluginValue, MAX_MANIFEST_BYTES, MAX_MODULE_BYTES,
};
use serde::Serialize;
use tauri::State;

/// Most plugins loaded at once.
const MAX_LOADED_PLUGINS: usize = 32;

/// Loaded plugins, keyed by stable id. Cloning the state
/// is cheap, so a command can move its clone into
/// `spawn_blocking`; each plugin has its own lock, so the
/// registry lock is never held across a call and one slow
/// plugin cannot stall the others.
#[derive(Clone, Default)]
pub struct PluginState {
    plugins: Arc<Mutex<Registry>>,
}

#[derive(Default)]
struct Registry {
    by_id: BTreeMap<u64, Entry>,
    next_id: u64,
}

/// Manifest facts are immutable, so listing and duplicate
/// checks never need the plugin's lock (which a long call
/// may hold).
struct Entry {
    summary: PluginSummary,
    plugin: Arc<Mutex<Plugin>>,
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

impl PluginState {
    fn plugin(&self, id: u64) -> Result<Arc<Mutex<Plugin>>, String> {
        let registry = self
            .plugins
            .lock()
            .map_err(|_| "plugin registry is unavailable".to_owned())?;
        registry
            .by_id
            .get(&id)
            .map(|entry| Arc::clone(&entry.plugin))
            .ok_or_else(|| format!("plugin {id} is not loaded"))
    }
}

/// What the frontend needs to show a loaded plugin.
#[derive(Clone, Serialize)]
pub struct PluginSummary {
    id: u64,
    name: String,
    version: String,
    capabilities: Vec<&'static str>,
    exports: Vec<String>,
}

/// Result of one plugin call, with any log output it wrote.
#[derive(Serialize)]
pub struct PluginCallResult {
    values: Vec<PluginValue>,
    log: Vec<String>,
    dropped_log_messages: usize,
}

fn summary(id: u64, plugin: &Plugin) -> PluginSummary {
    PluginSummary {
        id,
        name: plugin.manifest().name.clone(),
        version: plugin.manifest().version.clone(),
        capabilities: plugin.capabilities().names(),
        exports: plugin.exports().to_vec(),
    }
}

/// Reads at most `cap` bytes, rejecting larger files before
/// they are fully read into memory.
fn read_capped(path: &Path, cap: usize) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(cap).unwrap_or(u64::MAX) + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if bytes.len() > cap {
        return Err(format!("{} exceeds {cap} bytes", path.display()));
    }
    Ok(bytes)
}

fn load_plugin(
    state: &PluginState,
    directory: &str,
    granted: &[String],
) -> Result<PluginSummary, String> {
    let granted = CapabilitySet::granted(
        granted
            .iter()
            .map(|name| Capability::parse(name))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?,
    );
    let root = Path::new(directory)
        .canonicalize()
        .map_err(|_| format!("{directory} is not a directory"))?;
    if !root.is_dir() {
        return Err(format!("{directory} is not a directory"));
    }
    let manifest_bytes = read_capped(&root.join("manifest.json"), MAX_MANIFEST_BYTES)?;
    let manifest_text = String::from_utf8(manifest_bytes)
        .map_err(|_| "manifest.json is not valid UTF-8".to_owned())?;
    let manifest = Manifest::parse(&manifest_text).map_err(|error| error.to_string())?;

    let entry: PathBuf = root.join(&manifest.entry);
    let entry = entry
        .canonicalize()
        .map_err(|_| format!("entry module {} not found", manifest.entry))?;
    if !entry.starts_with(&root) {
        return Err("entry module escapes the plugin directory".to_owned());
    }
    let wasm = read_capped(&entry, MAX_MODULE_BYTES)?;
    /* Compiling and instantiating runs unlocked: the
     * registry lock is taken only to publish the result,
     * where the duplicate and capacity checks are repeated
     * against whatever loaded in the meantime. */
    let plugin = Plugin::load(manifest, &wasm, &granted).map_err(|error| error.to_string())?;

    let mut registry = state
        .plugins
        .lock()
        .map_err(|_| "plugin registry is unavailable".to_owned())?;
    let duplicate = registry
        .by_id
        .values()
        .any(|loaded| loaded.summary.name == plugin.manifest().name);
    if duplicate {
        return Err(format!(
            "plugin {} is already loaded",
            plugin.manifest().name
        ));
    }
    if registry.by_id.len() >= MAX_LOADED_PLUGINS {
        return Err(format!(
            "at most {MAX_LOADED_PLUGINS} plugins can be loaded at once"
        ));
    }
    registry.next_id += 1;
    let id = registry.next_id;
    let result = summary(id, &plugin);
    registry.by_id.insert(
        id,
        Entry {
            summary: result.clone(),
            plugin: Arc::new(Mutex::new(plugin)),
        },
    );
    drop(registry);
    Ok(result)
}

/// Loads a plugin directory with explicit capability grants.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_load(
    state: State<'_, PluginState>,
    directory: String,
    granted: Vec<String>,
) -> Result<PluginSummary, String> {
    let state = state.inner().clone();
    blocking(move || load_plugin(&state, &directory, &granted)).await
}

/// Lists loaded plugins.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_list(state: State<'_, PluginState>) -> Result<Vec<PluginSummary>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let registry = state
            .plugins
            .lock()
            .map_err(|_| "plugin registry is unavailable".to_owned())?;
        Ok(registry
            .by_id
            .values()
            .map(|entry| entry.summary.clone())
            .collect())
    })
    .await
}

/// Calls an exported plugin function. Only the plugin's
/// own lock is held across the call, never the registry's.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_call(
    state: State<'_, PluginState>,
    id: u64,
    function: String,
    args: Vec<PluginValue>,
) -> Result<PluginCallResult, String> {
    let state = state.inner().clone();
    blocking(move || {
        let plugin = state.plugin(id)?;
        let mut plugin = plugin
            .lock()
            .map_err(|_| "plugin is unavailable".to_owned())?;
        let values = plugin
            .call(&function, &args)
            .map_err(|error| error.to_string())?;
        Ok(PluginCallResult {
            values,
            log: plugin.take_log(),
            dropped_log_messages: plugin.dropped_log_messages(),
        })
    })
    .await
}

/// Unloads a plugin, dropping its instance and memory.
/// Waits for a call already running on it, on the blocking
/// thread, so an unloaded plugin is really gone when this
/// returns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_unload(state: State<'_, PluginState>, id: u64) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        let plugin = {
            let mut registry = state
                .plugins
                .lock()
                .map_err(|_| "plugin registry is unavailable".to_owned())?;
            registry
                .by_id
                .remove(&id)
                .map(|entry| entry.plugin)
                .ok_or_else(|| format!("plugin {id} is not loaded"))?
        };
        let _guard = plugin
            .lock()
            .map_err(|_| "plugin is unavailable".to_owned())?;
        Ok(())
    })
    .await
}
