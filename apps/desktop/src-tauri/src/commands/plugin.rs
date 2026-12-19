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
//!
//! Duplicate, capacity, and aggregate-memory refusals are
//! decided from the manifest and reserved before
//! instantiation, so a refused plugin never runs its
//! start function and concurrent loads cannot race past
//! the aggregate cap.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use palim_plugin::{
    Capability, CapabilitySet, Manifest, Plugin, PluginValue, MAX_MANIFEST_BYTES, MAX_MODULE_BYTES,
};
use serde::Serialize;

use super::blocking;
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
    /// Declared memory of installs and enables that have
    /// passed the aggregate check but not yet published.
    /// Reserving before instantiation is what makes the
    /// check mean anything: instantiating first and
    /// checking after runs the start function and allocates
    /// the memory of a plugin that is then refused, and
    /// concurrent loads could each pass a check that only
    /// counted published plugins.
    reserved_memory_bytes: usize,
    /// Installs in flight, counted against the installed
    /// cap alongside published entries.
    reserved_installs: usize,
    /// Names of installs in flight, counted as duplicates
    /// alongside published entries.
    reserved_names: BTreeSet<String>,
}

impl Registry {
    /// Declared memory of enabled plugins plus reservations
    /// for loads in flight: the aggregate the cap bounds.
    fn committed_memory_bytes(&self) -> usize {
        self.by_id
            .values()
            .filter(|entry| entry.plugin.is_some())
            .map(|entry| entry.memory_bytes)
            .sum::<usize>()
            + self.reserved_memory_bytes
    }

    fn check_aggregate_memory(&self, additional: usize) -> Result<(), String> {
        if self.committed_memory_bytes() + additional > MAX_AGGREGATE_MEMORY_BYTES {
            return Err(format!(
                "enabled plugins may declare at most {} MiB of memory in aggregate; disable one first",
                MAX_AGGREGATE_MEMORY_BYTES / (1024 * 1024)
            ));
        }
        Ok(())
    }

    /// Reserves an install slot, name, and declared memory
    /// before instantiation. Every refusal an install can
    /// meet -- duplicate, capacity, aggregate memory -- is
    /// decided here, so a refused plugin never runs.
    fn reserve_install(&mut self, name: &str, memory_bytes: usize) -> Result<(), String> {
        if self.reserved_names.contains(name)
            || self.by_id.values().any(|entry| entry.summary.name == name)
        {
            return Err(format!("plugin {name} is already installed"));
        }
        if self.by_id.len() + self.reserved_installs >= MAX_INSTALLED_PLUGINS {
            return Err(format!(
                "at most {MAX_INSTALLED_PLUGINS} plugins can be installed at once"
            ));
        }
        self.check_aggregate_memory(memory_bytes)?;
        self.reserved_installs += 1;
        self.reserved_names.insert(name.to_owned());
        self.reserved_memory_bytes += memory_bytes;
        Ok(())
    }

    fn release_install(&mut self, name: &str, memory_bytes: usize) {
        self.reserved_installs = self.reserved_installs.saturating_sub(1);
        self.reserved_names.remove(name);
        self.reserved_memory_bytes = self.reserved_memory_bytes.saturating_sub(memory_bytes);
    }

    /// Reserves declared memory for an enable, before
    /// instantiation, against the same aggregate.
    fn reserve_memory(&mut self, memory_bytes: usize) -> Result<(), String> {
        self.check_aggregate_memory(memory_bytes)?;
        self.reserved_memory_bytes += memory_bytes;
        Ok(())
    }

    const fn release_memory(&mut self, memory_bytes: usize) {
        self.reserved_memory_bytes = self.reserved_memory_bytes.saturating_sub(memory_bytes);
    }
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

    /// Calls a byte-convention function on an enabled
    /// plugin, with the same generation check as the
    /// command calls: a disable that landed while the call
    /// waited for the plugin lock wins. Log output is
    /// drained so it cannot accumulate across image bands.
    pub(crate) fn call_bytes(
        &self,
        id: u64,
        function: &str,
        input: &[u8],
    ) -> Result<Vec<u8>, String> {
        let (plugin, generation) = self.plugin(id)?;
        let mut plugin = plugin
            .lock()
            .map_err(|_| "plugin is unavailable".to_owned())?;
        if !self.still_enabled(id, generation) {
            return Err("plugin was disabled before the call ran".to_owned());
        }
        let bytes = plugin
            .call_bytes(function, input)
            .map_err(|error| error.to_string())?;
        plugin.take_log();
        drop(plugin);
        Ok(bytes)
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
    /* Duplicate, capacity, and aggregate-memory checks all
     * run against the manifest, before instantiation, and
     * reserve their slot: a refused plugin's start
     * function never runs, and a concurrent install or
     * enable counts this reservation instead of racing
     * past the same check. Compiling and instantiating
     * then runs unlocked. */
    let name = manifest.name.clone();
    let memory_bytes = manifest.limits.memory_bytes;
    state.registry()?.reserve_install(&name, memory_bytes)?;
    let plugin = match instantiate(&root, manifest, granted) {
        Ok(plugin) => plugin,
        Err(error) => {
            if let Ok(mut registry) = state.registry() {
                registry.release_install(&name, memory_bytes);
            }
            return Err(error);
        }
    };
    let mut registry = state.registry()?;
    registry.release_install(&name, memory_bytes);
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

fn enable_plugin(state: &PluginState, id: u64) -> Result<PluginSummary, String> {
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
            return Ok(entry.summary.clone());
        }
        if entry.enabling {
            return Err(format!(
                "plugin {} is already being enabled",
                entry.summary.name
            ));
        }
        entry.enabling = true;
        entry.generation += 1;
        let claimed = (
            entry.directory.clone(),
            entry.granted.clone(),
            entry.summary.name.clone(),
            entry.generation,
        );
        drop(registry);
        claimed
    };
    let loaded = load_for_enable(state, id, generation, &directory, &granted, &name);
    let mut registry = state.registry()?;
    /* The memory reservation is held until this lock
     * publishes the entry, so no concurrent load can take
     * the aggregate room in between. */
    if let Ok((_, reserved)) = &loaded {
        registry.release_memory(*reserved);
    }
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
    let (plugin, _) = loaded?;
    entry.summary = summary(id, &directory, &granted, &plugin);
    entry.memory_bytes = plugin.manifest().limits.memory_bytes;
    entry.plugin = Some(Arc::new(Mutex::new(plugin)));
    let summary = entry.summary.clone();
    drop(registry);
    Ok(summary)
}

/// Reads the manifest, reserves the declared memory
/// against the aggregate cap, and only then instantiates:
/// an enable refused for aggregate memory never runs the
/// plugin's start function. On success the reservation
/// stays held and its size is returned with the plugin;
/// the caller releases it under the publish lock, where
/// the entry itself starts counting. On failure the
/// reservation is already released.
fn load_for_enable(
    state: &PluginState,
    id: u64,
    generation: u64,
    directory: &str,
    granted: &[String],
    name: &str,
) -> Result<(Plugin, usize), String> {
    let (root, manifest) = read_manifest(directory)?;
    if manifest.name != name {
        return Err(format!(
            "directory now holds plugin {}, not {name}; uninstall and install again",
            manifest.name
        ));
    }
    let memory_bytes = manifest.limits.memory_bytes;
    {
        let mut registry = state.registry()?;
        /* A disable that landed while the manifest was
         * being read wins before anything instantiates. */
        let current = registry
            .by_id
            .get(&id)
            .is_some_and(|entry| entry.generation == generation && entry.plugin.is_none());
        if !current {
            return Err(format!("plugin {name} was disabled while enabling"));
        }
        registry.reserve_memory(memory_bytes)?;
    }
    match instantiate(&root, manifest, granted) {
        Ok(plugin) => Ok((plugin, memory_bytes)),
        Err(error) => {
            if let Ok(mut registry) = state.registry() {
                registry.release_memory(memory_bytes);
            }
            Err(error)
        }
    }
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
    blocking(move || enable_plugin(&state, id)).await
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

#[cfg(test)]
mod tests {
    use super::{
        enable_plugin, install_plugin, PluginState, Registry, MAX_AGGREGATE_MEMORY_BYTES,
        MAX_INSTALLED_PLUGINS,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const MIB: usize = 1024 * 1024;
    /// A module with no sections: loads, exports nothing.
    const EMPTY_MODULE: &[u8] = b"\0asm\x01\0\0\0";
    /// A module whose start function spins forever: if it
    /// is instantiated, loading ends in fuel exhaustion
    /// rather than any refusal decided before it.
    const SPINNING_START: &[u8] = &[
        0, b'a', b's', b'm', 1, 0, 0, 0, // header
        1, 4, 1, 0x60, 0, 0, // type: () -> ()
        3, 2, 1, 0, // function of type 0
        8, 1, 0, // start function 0
        10, 9, 1, 7, 0, 0x03, 0x40, 0x0c, 0, 0x0b, 0x0b, // loop { br 0 }
    ];

    fn plugin_dir(name: &str, memory_mib: usize, wasm: &[u8]) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "palim-plugin-test-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"name":"{name}","version":"0.1.0","api":1,"entry":"plugin.wasm",
                    "limits":{{"memory_bytes":{},"fuel_per_call":100000}}}}"#,
                memory_mib * MIB
            ),
        )
        .unwrap();
        std::fs::write(dir.join("plugin.wasm"), wasm).unwrap();
        dir
    }

    #[test]
    fn reservations_count_against_every_cap_until_released() {
        let mut registry = Registry::default();
        /* Aggregate: reservations alone can fill it. */
        registry
            .reserve_install("big", MAX_AGGREGATE_MEMORY_BYTES)
            .unwrap();
        assert!(registry.reserve_install("other", MIB).is_err());
        assert!(registry.reserve_memory(MIB).is_err());
        /* Duplicate: a reserved name is taken. */
        assert!(registry.reserve_install("big", 0).is_err());
        registry.release_install("big", MAX_AGGREGATE_MEMORY_BYTES);
        registry.reserve_install("other", MIB).unwrap();
        registry.release_install("other", MIB);

        /* Capacity: reserved installs count as installed. */
        for index in 0..MAX_INSTALLED_PLUGINS {
            registry.reserve_install(&format!("p{index}"), 0).unwrap();
        }
        assert!(registry.reserve_install("one-too-many", 0).is_err());
    }

    #[test]
    fn install_over_the_aggregate_cap_never_instantiates() {
        let state = PluginState::default();
        let mut dirs = Vec::new();
        /* Four plugins at the 64 MiB per-plugin ceiling
         * fill the 256 MiB aggregate exactly. */
        for index in 0..4 {
            let dir = plugin_dir(&format!("filler{index}"), 64, EMPTY_MODULE);
            install_plugin(&state, dir.to_str().unwrap(), &[]).unwrap();
            dirs.push(dir);
        }
        /* The fifth would exceed the aggregate. Its start
         * function spins, so instantiating it would report
         * fuel exhaustion; refused from the manifest, it
         * reports the aggregate cap instead. */
        let dir = plugin_dir("spinner", 64, SPINNING_START);
        let error = install_plugin(&state, dir.to_str().unwrap(), &[])
            .err()
            .unwrap();
        assert!(error.contains("aggregate"), "{error}");
        dirs.push(dir);
        for dir in dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn enable_over_the_aggregate_cap_never_instantiates() {
        let state = PluginState::default();
        let mut dirs = Vec::new();
        let spinner_dir = plugin_dir("spinner", 64, EMPTY_MODULE);
        let spinner = install_plugin(&state, spinner_dir.to_str().unwrap(), &[]).unwrap();
        dirs.push(spinner_dir.clone());
        /* Disable it, then fill the aggregate with others. */
        {
            let mut registry = state.registry().unwrap();
            let entry = registry.by_id.get_mut(&spinner.id).unwrap();
            entry.plugin = None;
            entry.summary.enabled = false;
            drop(registry);
        }
        for index in 0..4 {
            let dir = plugin_dir(&format!("filler{index}"), 64, EMPTY_MODULE);
            install_plugin(&state, dir.to_str().unwrap(), &[]).unwrap();
            dirs.push(dir);
        }
        /* Its files now spin in the start function; enabling
         * over the aggregate cap must refuse before that
         * function can run. */
        std::fs::write(spinner_dir.join("plugin.wasm"), SPINNING_START).unwrap();
        let error = enable_plugin(&state, spinner.id).err().unwrap();
        assert!(error.contains("aggregate"), "{error}");
        for dir in dirs {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
