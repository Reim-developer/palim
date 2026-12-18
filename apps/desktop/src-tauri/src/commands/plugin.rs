//! Plugin management commands over `palim-plugin`.
//!
//! Installing takes a plugin directory (holding
//! `manifest.json` and the entry module it names) plus the
//! capabilities the user explicitly grants. Inspecting a
//! directory reads only its manifest, so the panel can show
//! what the plugin requests before the user grants
//! anything. Nothing is granted by default, grants are not
//! persisted anywhere, and the entry path must stay inside
//! the directory after canonicalization, which is what
//! stops symlink escapes.
//!
//! Disabling drops the instance and its memory while
//! keeping the installation record; enabling reloads from
//! the same directory with the same grants. Uninstalling
//! removes the record entirely. None of this touches the
//! plugin's files on disk.

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_plugin::{
    Capability, CapabilitySet, Manifest, Plugin, PluginValue, MAX_MANIFEST_BYTES, MAX_MODULE_BYTES,
};
use serde::Serialize;
use tauri::State;

/// Most plugins installed at once.
const MAX_INSTALLED_PLUGINS: usize = 32;
/// Most linear memory enabled plugins may declare in
/// aggregate. Per-plugin caps alone allow 32 plugins at
/// 64 MiB each; the aggregate is the real bound.
const MAX_AGGREGATE_MEMORY_BYTES: usize = 256 * 1024 * 1024;

/// Installed plugins, keyed by stable id. Cloning the state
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

/// One installed plugin. Manifest facts are immutable, so
/// listing and duplicate checks never need the plugin's
/// lock (which a long call may hold). A disabled plugin
/// keeps its record and grants but no instance.
struct Entry {
    summary: PluginSummary,
    directory: String,
    granted: Vec<String>,
    plugin: Option<Arc<Mutex<Plugin>>>,
    /// Declared linear-memory cap while enabled.
    memory_bytes: usize,
    /// Bumped on every enable claim and disable, so a call
    /// or enable that started before a disable can tell it
    /// lost the race instead of acting on a stale instance.
    generation: u64,
    /// An enable is instantiating outside the registry lock.
    enabling: bool,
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
    fn registry(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.plugins
            .lock()
            .map_err(|_| "plugin registry is unavailable".to_owned())
    }

    fn plugin(&self, id: u64) -> Result<(Arc<Mutex<Plugin>>, u64), String> {
        let registry = self.registry()?;
        let entry = registry
            .by_id
            .get(&id)
            .ok_or_else(|| format!("plugin {id} is not installed"))?;
        let plugin = entry.plugin.clone();
        let generation = entry.generation;
        let name = entry.summary.name.clone();
        drop(registry);
        plugin
            .map(|plugin| (plugin, generation))
            .ok_or_else(|| format!("plugin {name} is disabled"))
    }

    /// Whether `generation` is still the enabled instance
    /// for `id`. Checked after taking the plugin lock: a
    /// disable that landed while the call waited must win.
    fn still_enabled(&self, id: u64, generation: u64) -> bool {
        self.registry().is_ok_and(|registry| {
            registry
                .by_id
                .get(&id)
                .is_some_and(|entry| entry.plugin.is_some() && entry.generation == generation)
        })
    }
}

/// What the frontend needs to show an installed plugin.
#[derive(Clone, Serialize)]
pub struct PluginSummary {
    id: u64,
    name: String,
    version: String,
    /// Directory the plugin was installed from.
    directory: String,
    /// Whether an instance is loaded.
    enabled: bool,
    /// Capabilities the manifest requests.
    capabilities: Vec<&'static str>,
    /// Capabilities the user granted at install time.
    granted: Vec<String>,
    /// Exported function names from the loaded instance;
    /// the last known list while disabled.
    exports: Vec<String>,
    /// Exports following the text convention.
    text_exports: Vec<String>,
}

/// A manifest read without loading the plugin, so the user
/// sees what it requests before granting anything.
#[derive(Serialize)]
pub struct PluginManifestInfo {
    name: String,
    version: String,
    entry: String,
    /// Capabilities the manifest requests.
    capabilities: Vec<&'static str>,
    /// Every capability this host can grant, so the panel
    /// offers exactly the vocabulary.
    grantable: Vec<&'static str>,
}

/// Result of one scalar plugin call, with its log output.
#[derive(Serialize)]
pub struct PluginCallResult {
    values: Vec<PluginValue>,
    log: Vec<String>,
    dropped_log_messages: usize,
}

/// Result of one text plugin call, with its log output.
#[derive(Serialize)]
pub struct PluginTextResult {
    text: String,
    log: Vec<String>,
    dropped_log_messages: usize,
}

fn summary(id: u64, directory: &str, granted: &[String], plugin: &Plugin) -> PluginSummary {
    PluginSummary {
        id,
        name: plugin.manifest().name.clone(),
        version: plugin.manifest().version.clone(),
        directory: directory.to_owned(),
        enabled: true,
        capabilities: plugin.capabilities().names(),
        granted: granted.to_vec(),
        exports: plugin.exports().to_vec(),
        text_exports: plugin
            .exports()
            .iter()
            .filter(|name| plugin.is_text_function(name))
            .cloned()
            .collect(),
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

/// Reads and validates the manifest in a plugin directory,
/// returning the canonical directory with it. Loads nothing.
fn read_manifest(directory: &str) -> Result<(PathBuf, Manifest), String> {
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
    Ok((root, manifest))
}

fn instantiate(root: &Path, manifest: Manifest, granted: &[String]) -> Result<Plugin, String> {
    let granted_set = CapabilitySet::granted(
        granted
            .iter()
            .map(|name| Capability::parse(name))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?,
    );
    let entry: PathBuf = root.join(&manifest.entry);
    let entry = entry
        .canonicalize()
        .map_err(|_| format!("entry module {} not found", manifest.entry))?;
    if !entry.starts_with(root) {
        return Err("entry module escapes the plugin directory".to_owned());
    }
    let wasm = read_capped(&entry, MAX_MODULE_BYTES)?;
    Plugin::load(manifest, &wasm, &granted_set).map_err(|error| error.to_string())
}

fn install_plugin(
    state: &PluginState,
    directory: &str,
    granted: &[String],
) -> Result<PluginSummary, String> {
    let (root, manifest) = read_manifest(directory)?;
    /* Compiling and instantiating runs unlocked: the
     * registry lock is taken only to publish the result,
     * where the duplicate and capacity checks are repeated
     * against whatever installed in the meantime. */
    let plugin = instantiate(&root, manifest, granted)?;
    let mut registry = state.registry()?;
    let duplicate = registry
        .by_id
        .values()
        .any(|installed| installed.summary.name == plugin.manifest().name);
    if duplicate {
        return Err(format!(
            "plugin {} is already installed",
            plugin.manifest().name
        ));
    }
    if registry.by_id.len() >= MAX_INSTALLED_PLUGINS {
        return Err(format!(
            "at most {MAX_INSTALLED_PLUGINS} plugins can be installed at once"
        ));
    }
    let aggregate: usize = registry
        .by_id
        .values()
        .filter(|entry| entry.plugin.is_some())
        .map(|entry| entry.memory_bytes)
        .sum();
    if aggregate + plugin.manifest().limits.memory_bytes > MAX_AGGREGATE_MEMORY_BYTES {
        return Err(format!(
            "enabled plugins may declare at most {} MiB of memory in aggregate; disable one first",
            MAX_AGGREGATE_MEMORY_BYTES / (1024 * 1024)
        ));
    }
    registry.next_id += 1;
    let id = registry.next_id;
    let result = summary(id, directory, granted, &plugin);
    registry.by_id.insert(
        id,
        Entry {
            summary: result.clone(),
            directory: directory.to_owned(),
            granted: granted.to_vec(),
            memory_bytes: plugin.manifest().limits.memory_bytes,
            generation: 0,
            enabling: false,
            plugin: Some(Arc::new(Mutex::new(plugin))),
        },
    );
    drop(registry);
    Ok(result)
}

/// Reads a plugin directory's manifest without loading it,
/// so grants are chosen with the request in view.
#[tauri::command]
pub async fn plugin_inspect(directory: String) -> Result<PluginManifestInfo, String> {
    blocking(move || {
        let (_root, manifest) = read_manifest(&directory)?;
        Ok(PluginManifestInfo {
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            entry: manifest.entry.clone(),
            capabilities: manifest.capabilities.names(),
            grantable: Capability::ALL.iter().map(|c| c.as_str()).collect(),
        })
    })
    .await
}

/// Installs a plugin directory with explicit capability
/// grants and loads it.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_install(
    state: State<'_, PluginState>,
    directory: String,
    granted: Vec<String>,
) -> Result<PluginSummary, String> {
    let state = state.inner().clone();
    blocking(move || install_plugin(&state, &directory, &granted)).await
}

/// Loads a plugin directory with explicit capability grants.
/// Kept as the install alias older callers use.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_load(
    state: State<'_, PluginState>,
    directory: String,
    granted: Vec<String>,
) -> Result<PluginSummary, String> {
    let state = state.inner().clone();
    blocking(move || install_plugin(&state, &directory, &granted)).await
}

/// Lists installed plugins, enabled and disabled.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_list(state: State<'_, PluginState>) -> Result<Vec<PluginSummary>, String> {
    let state = state.inner().clone();
    blocking(move || {
        let registry = state.registry()?;
        Ok(registry
            .by_id
            .values()
            .map(|entry| entry.summary.clone())
            .collect())
    })
    .await
}

/// Enables an installed plugin by reloading it from its
/// directory with the grants chosen at install time. A
/// plugin whose files changed since install loads the new
/// files; the manifest must still match the installed name.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_enable(
    state: State<'_, PluginState>,
    id: u64,
) -> Result<PluginSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        /* Claim the enable under the lock: a second enable
         * is refused instead of instantiating a rival, and
         * the generation tells this enable whether a
         * disable landed while it was loading. */
        let (directory, granted, name, generation) = {
            let mut registry = state.registry()?;
            let entry = registry
                .by_id
                .get_mut(&id)
                .ok_or_else(|| format!("plugin {id} is not installed"))?;
            if entry.plugin.is_some() {
                let summary = entry.summary.clone();
                drop(registry);
                return Ok(summary);
            }
            if entry.enabling {
                return Err(format!("plugin {} is already being enabled", entry.summary.name));
            }
            entry.enabling = true;
            entry.generation += 1;
            let found = (
                entry.directory.clone(),
                entry.granted.clone(),
                entry.summary.name.clone(),
                entry.generation,
            );
            drop(registry);
            found
        };
        let loaded = (|| {
            let (root, manifest) = read_manifest(&directory)?;
            if manifest.name != name {
                return Err(format!(
                    "directory now holds plugin {}, not {name}; uninstall and install again",
                    manifest.name
                ));
            }
            instantiate(&root, manifest, &granted)
        })();
        let mut registry = state.registry()?;
        let Some(entry) = registry.by_id.get_mut(&id) else {
            return Err(format!("plugin {id} is not installed"));
        };
        entry.enabling = false;
        if entry.generation != generation || entry.plugin.is_some() {
            /* A disable or uninstall won the race; the
             * freshly loaded instance is dropped, never
             * published over it. */
            return Err(format!("plugin {name} was disabled while enabling"));
        }
        let plugin = loaded?;
        let aggregate: usize = registry
            .by_id
            .iter()
            .filter(|(other, entry)| **other != id && entry.plugin.is_some())
            .map(|(_, entry)| entry.memory_bytes)
            .sum();
        if aggregate + plugin.manifest().limits.memory_bytes > MAX_AGGREGATE_MEMORY_BYTES {
            return Err(format!(
                "enabled plugins may declare at most {} MiB of memory in aggregate; disable one first",
                MAX_AGGREGATE_MEMORY_BYTES / (1024 * 1024)
            ));
        }
        let entry = registry
            .by_id
            .get_mut(&id)
            .ok_or_else(|| format!("plugin {id} is not installed"))?;
        entry.summary = summary(id, &directory, &granted, &plugin);
        entry.memory_bytes = plugin.manifest().limits.memory_bytes;
        entry.plugin = Some(Arc::new(Mutex::new(plugin)));
        let summary = entry.summary.clone();
        drop(registry);
        Ok(summary)
    })
    .await
}

/// Disables an installed plugin, dropping its instance and
/// memory. The record and grants stay for re-enabling.
/// Waits for a call already running on it, on the blocking
/// thread, so a disabled plugin is really gone when this
/// returns.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_disable(
    state: State<'_, PluginState>,
    id: u64,
) -> Result<PluginSummary, String> {
    let state = state.inner().clone();
    blocking(move || {
        let plugin = {
            let mut registry = state.registry()?;
            let entry = registry
                .by_id
                .get_mut(&id)
                .ok_or_else(|| format!("plugin {id} is not installed"))?;
            entry.summary.enabled = false;
            entry.generation += 1;
            let plugin = entry.plugin.take();
            drop(registry);
            plugin
        };
        if let Some(plugin) = plugin {
            let _guard = plugin
                .lock()
                .map_err(|_| "plugin is unavailable".to_owned())?;
        }
        let registry = state.registry()?;
        registry
            .by_id
            .get(&id)
            .map(|entry| entry.summary.clone())
            .ok_or_else(|| format!("plugin {id} is not installed"))
    })
    .await
}

/// Uninstalls a plugin, removing its record and dropping
/// its instance. Files on disk are untouched.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_uninstall(state: State<'_, PluginState>, id: u64) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        let plugin = {
            let mut registry = state.registry()?;
            registry
                .by_id
                .remove(&id)
                .map(|entry| entry.plugin)
                .ok_or_else(|| format!("plugin {id} is not installed"))?
        };
        if let Some(plugin) = plugin {
            let _guard = plugin
                .lock()
                .map_err(|_| "plugin is unavailable".to_owned())?;
        }
        Ok(())
    })
    .await
}

/// Unloads a plugin. Kept as the uninstall alias older
/// callers use.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_unload(state: State<'_, PluginState>, id: u64) -> Result<(), String> {
    plugin_uninstall(state, id).await
}

/// Calls an exported plugin function with scalar arguments.
/// Only the plugin's own lock is held across the call, never
/// the registry's.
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
        let (plugin, generation) = state.plugin(id)?;
        let mut plugin = plugin
            .lock()
            .map_err(|_| "plugin is unavailable".to_owned())?;
        if !state.still_enabled(id, generation) {
            return Err("plugin was disabled before the call ran".to_owned());
        }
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

/// Calls a text-convention plugin function with bounded
/// UTF-8 text through guest memory.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn plugin_call_text(
    state: State<'_, PluginState>,
    id: u64,
    function: String,
    text: String,
) -> Result<PluginTextResult, String> {
    let state = state.inner().clone();
    blocking(move || {
        let (plugin, generation) = state.plugin(id)?;
        let mut plugin = plugin
            .lock()
            .map_err(|_| "plugin is unavailable".to_owned())?;
        if !state.still_enabled(id, generation) {
            return Err("plugin was disabled before the call ran".to_owned());
        }
        let text = plugin
            .call_text(&function, &text)
            .map_err(|error| error.to_string())?;
        Ok(PluginTextResult {
            text,
            log: plugin.take_log(),
            dropped_log_messages: plugin.dropped_log_messages(),
        })
    })
    .await
}
