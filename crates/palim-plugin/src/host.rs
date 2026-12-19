//! Loading and calling one sandboxed plugin instance.
//!
//! The sandbox is wasmi, a pure-Rust interpreter: no JIT
//! code generation, a far smaller trusted surface than a
//! native-code engine, and built-in fuel metering. Slower
//! execution is the accepted trade for editor extensions.
//! There is no WASI layer, so filesystem, network, and
//! environment access do not exist to be granted; the only
//! imports a module may declare are the capability host
//! functions it was explicitly granted, checked by name and
//! signature before instantiation.

use std::time::Instant;

use wasmi::{
    Caller, CompilationMode, Config, Engine, Extern, ExternType, Linker, Module, Store,
    StoreLimits, StoreLimitsBuilder, TrapCode, Val, ValType,
};

use crate::capability::{Capability, CapabilitySet};
use crate::manifest::Manifest;
use crate::policy::{
    MAX_DECLARED_ITEMS, MAX_LOG_BYTES, MAX_LOG_MESSAGES, MAX_LOG_MESSAGE_BYTES, MAX_MODULE_BYTES,
    MAX_SECTIONS,
};
use crate::value::PluginValue;
use crate::{PluginError, Result};

/// Host import module name for capability functions.
pub const HOST_MODULE: &str = "palim";

/// Fuel charged for one `palim.log` call, before its
/// per-byte cost. Host work is not metered by the
/// interpreter, so an uncharged log call is an
/// amplification channel: a guest loop of a few
/// instructions per iteration made the host allocate, copy,
/// and UTF-8-validate 4 KiB per call -- and invalid UTF-8
/// never fills the log buffer, so nothing else stopped it.
/// The charge is taken before any host work, sized to the
/// claimed message length, and exhausting the budget traps
/// exactly like guest execution running out of fuel.
const LOG_FUEL_BASE: u64 = 128;
/// Fuel charged per claimed log-message byte, capped at
/// [`MAX_LOG_MESSAGE_BYTES`] claimed bytes.
const LOG_FUEL_PER_BYTE: u64 = 4;
/// Fuel charged for one `palim.clock_ms` call: reading a
/// monotonic clock is host work a tight guest loop could
/// otherwise repeat unmetered.
const CLOCK_FUEL: u64 = 64;

/// Most exported functions one plugin may declare.
pub const MAX_EXPORTS: usize = 1_000;
/// Most total export-name bytes one plugin may declare.
pub const MAX_EXPORT_NAME_BYTES: usize = 64 * 1024;

/// Host-side state reachable from capability functions.
pub struct HostState {
    limits: StoreLimits,
    log: Vec<String>,
    log_bytes: usize,
    dropped_log_messages: usize,
    loaded_at: Instant,
}

/// One loaded, instantiated plugin.
pub struct Plugin {
    pub(crate) manifest: Manifest,
    pub(crate) granted: CapabilitySet,
    pub(crate) store: Store<HostState>,
    pub(crate) instance: wasmi::Instance,
    pub(crate) exports: Vec<String>,
}

impl Plugin {
    /// Validates, instantiates, and starts a plugin.
    ///
    /// `granted` is the caller's explicit grant set, normally
    /// from user approval. Every capability the manifest
    /// requests must be in it; extra grants the manifest does
    /// not request are not exposed to the module.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::CapabilityNotGranted`] for an
    /// ungranted request, [`PluginError::InvalidModule`] for
    /// oversized or invalid module bytes,
    /// [`PluginError::ForbiddenImport`] for any import outside
    /// the granted capability surface (including all WASI
    /// imports), and [`PluginError::Instantiation`] when the
    /// start function traps or exhausts its fuel.
    pub fn load(manifest: Manifest, wasm: &[u8], granted: &CapabilitySet) -> Result<Self> {
        granted.check_grants(&manifest.capabilities)?;
        if wasm.len() > MAX_MODULE_BYTES {
            return Err(PluginError::InvalidModule(format!(
                "module exceeds {MAX_MODULE_BYTES} bytes"
            )));
        }
        // Text format is a development convenience, not a
        // distribution format: only binary modules load.
        if !wasm.starts_with(b"\0asm") {
            return Err(PluginError::InvalidModule(
                "module is not a binary WebAssembly module".to_owned(),
            ));
        }

        /* Shape caps come from the section headers, before
         * translation: declared section and item counts
         * drive load-time work no fuel budget covers. */
        audit_module_shape(wasm)?;
        let engine = Engine::new(&engine_config());
        let module = Module::new(&engine, wasm)
            .map_err(|error| PluginError::InvalidModule(error.to_string()))?;
        audit_imports(&module, &manifest.capabilities)?;
        /* Export caps are also checked before instantiation:
         * a refused module's start function must not run.
         * Exports are listed in every summary clone, so
         * their count and total name bytes are capped at
         * load: a module with 100,000 exports is refused,
         * not summarized. */
        let exports = audit_exports(&module)?;

        let limits = StoreLimitsBuilder::new()
            .memory_size(manifest.limits.memory_bytes)
            .table_elements(10_000)
            .instances(1)
            .tables(4)
            .memories(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(
            &engine,
            HostState {
                limits,
                log: Vec::new(),
                log_bytes: 0,
                dropped_log_messages: 0,
                loaded_at: Instant::now(),
            },
        );
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(manifest.limits.fuel_per_call)
            .map_err(|error| PluginError::Instantiation(error.to_string()))?;

        let mut linker = <Linker<HostState>>::new(&engine);
        define_capabilities(&mut linker, &manifest.capabilities)?;
        let instance = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|error| map_trap(&error))?;

        Ok(Self {
            manifest,
            granted: granted.clone(),
            store,
            instance,
            exports,
        })
    }

    /// The validated manifest this plugin loaded from.
    #[must_use]
    pub const fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Capabilities actually exposed to the module: exactly
    /// what the manifest requested and the caller granted.
    #[must_use]
    pub const fn capabilities(&self) -> &CapabilitySet {
        &self.manifest.capabilities
    }

    /// Grant set the caller supplied at load time.
    #[must_use]
    pub const fn granted(&self) -> &CapabilitySet {
        &self.granted
    }

    /// Exported function names, sorted.
    #[must_use]
    pub fn exports(&self) -> &[String] {
        &self.exports
    }

    /// Calls an exported function under a fresh fuel budget.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::InvalidCall`] for a missing
    /// export or argument mismatch,
    /// [`PluginError::FuelExhausted`] when the budget runs
    /// out, and [`PluginError::Trap`] for other traps. A
    /// trapped or fuel-exhausted plugin stays loaded; its
    /// memory may be in any state the module left it in.
    pub fn call(&mut self, function: &str, args: &[PluginValue]) -> Result<Vec<PluginValue>> {
        let func = self
            .instance
            .get_func(&self.store, function)
            .ok_or_else(|| {
                PluginError::InvalidCall(format!("plugin has no exported function {function:?}"))
            })?;
        let ty = func.ty(&self.store);
        let params = ty.params();
        if params.len() != args.len()
            || !args
                .iter()
                .zip(params)
                .all(|(arg, param)| arg.matches(*param))
        {
            return Err(PluginError::InvalidCall(format!(
                "{function:?} takes {} scalar arguments of matching types",
                params.len()
            )));
        }
        let inputs: Vec<Val> = args.iter().map(|arg| arg.to_val()).collect();
        let mut outputs = vec![Val::I32(0); ty.results().len()];
        self.refuel()?;
        func.call(&mut self.store, &inputs, &mut outputs)
            .map_err(|error| map_trap(&error))?;
        outputs.iter().map(PluginValue::from_val).collect()
    }

    /// Grants one fresh fuel budget. Scalar calls refuel
    /// once; the text convention refuels once for its whole
    /// allocate-call-free sequence.
    pub(crate) fn refuel(&mut self) -> Result<()> {
        self.store
            .set_fuel(self.manifest.limits.fuel_per_call)
            .map_err(|error| PluginError::Trap(error.to_string()))
    }

    /// Drains log messages written through the `log`
    /// capability, oldest first.
    pub fn take_log(&mut self) -> Vec<String> {
        let state = self.store.data_mut();
        state.log_bytes = 0;
        std::mem::take(&mut state.log)
    }

    /// Log messages dropped because the buffer was full.
    #[must_use]
    pub fn dropped_log_messages(&self) -> usize {
        self.store.data().dropped_log_messages
    }
}

fn engine_config() -> Config {
    let mut config = Config::default();
    config.consume_fuel(true);
    /* Translate eagerly at load: wasmi 2 defaults to lazy
     * translation, which charges translation fuel to whichever
     * call first touches a function, making a call's fuel use
     * depend on execution history. */
    config.compilation_mode(CompilationMode::Eager);
    // One memory, 32-bit addressing, no SIMD or tail calls:
    // the smallest surface that runs ordinary extensions.
    // Memory64 and SIMD are compiled out (their wasmi crate
    // features are off), so no config switch exists for them.
    config.wasm_multi_memory(false);
    config.wasm_tail_call(false);
    /* Stack heights are bytes in wasmi 2; these preserve the
     * previous caps of 512 initial and 16,384 maximum
     * 8-byte value-stack slots, at the same recursion depth. */
    config.set_max_stack_height(16_384 * 8);
    config.set_min_stack_height(512 * 8);
    config.set_max_recursion_depth(256);
    config
}

/// Every import must be a granted capability function with
/// the exact host signature. Anything else -- WASI, another
/// plugin, an imported memory or global -- is rejected by
/// name before instantiation.
fn audit_imports(module: &Module, capabilities: &CapabilitySet) -> Result<()> {
    for import in module.imports() {
        let allowed = import.module() == HOST_MODULE
            && match import.name() {
                "log" => {
                    capabilities.contains(Capability::Log)
                        && signature_matches(
                            import.ty(),
                            &[ValType::I32, ValType::I32],
                            &[ValType::I32],
                        )
                }
                "clock_ms" => {
                    capabilities.contains(Capability::Clock)
                        && signature_matches(import.ty(), &[], &[ValType::I64])
                }
                _ => false,
            };
        if !allowed {
            return Err(PluginError::ForbiddenImport(format!(
                "{}.{}",
                import.module(),
                import.name()
            )));
        }
    }
    Ok(())
}

/// Exported function names, sorted, under the count and
/// name-byte caps. Runs on the translated module, before
/// instantiation, so a refused module never executes.
fn audit_exports(module: &Module) -> Result<Vec<String>> {
    let mut exports: Vec<String> = Vec::new();
    let mut export_bytes = 0_usize;
    for export in module.exports() {
        if !matches!(export.ty(), ExternType::Func(_)) {
            continue;
        }
        export_bytes += export.name().len();
        if exports.len() >= MAX_EXPORTS || export_bytes > MAX_EXPORT_NAME_BYTES {
            return Err(PluginError::InvalidModule(format!(
                "module exports more than {MAX_EXPORTS} functions or {MAX_EXPORT_NAME_BYTES} name bytes"
            )));
        }
        exports.push(export.name().to_owned());
    }
    exports.sort();
    Ok(exports)
}

/// Section and declared-item caps, read from the section
/// headers before translation.
///
/// Only framing is parsed here: a section id byte, its
/// LEB128 size, and -- for vector sections -- the declared
/// item count that starts the payload. Anything malformed
/// defers to the real parser, which rejects it; this scan
/// rejects only counts that are unambiguously over a cap,
/// so it never refuses a module the parser would accept
/// within the caps, and a hostile count is refused before
/// the translator allocates for it.
fn audit_module_shape(wasm: &[u8]) -> Result<()> {
    /* Header: magic plus version, already checked. */
    let mut offset = 8_usize;
    let mut sections = 0_usize;
    let mut declared_items = 0_u64;
    while offset < wasm.len() {
        sections += 1;
        if sections > MAX_SECTIONS {
            return Err(PluginError::InvalidModule(format!(
                "module declares more than {MAX_SECTIONS} sections"
            )));
        }
        let section_id = wasm[offset];
        offset += 1;
        let Some((size, next)) = read_leb128(wasm, offset) else {
            return Ok(());
        };
        offset = next;
        /* Vector sections (type, import, function, table,
         * memory, global, export, element, code, data) and
         * the data-count section start their payload with
         * the declared count. Custom (0) and start (8)
         * sections declare no items. An unknown id defers
         * to the parser, which rejects it in order. */
        if matches!(section_id, 1..=7 | 9..=13) {
            let Some((count, _)) = read_leb128(wasm, offset) else {
                return Ok(());
            };
            declared_items = declared_items.saturating_add(count);
            if declared_items > MAX_DECLARED_ITEMS {
                return Err(PluginError::InvalidModule(format!(
                    "module declares more than {MAX_DECLARED_ITEMS} items in total"
                )));
            }
        } else if section_id > 13 {
            return Ok(());
        }
        let Some(end) = usize::try_from(size)
            .ok()
            .and_then(|size| offset.checked_add(size))
        else {
            return Ok(());
        };
        if end > wasm.len() {
            return Ok(());
        }
        offset = end;
    }
    Ok(())
}

/// One unsigned LEB128 value of at most five bytes (the
/// `u32` framing every section header uses), with the
/// offset just past it. `None` for a truncated or
/// overlong encoding, which the real parser rejects.
fn read_leb128(bytes: &[u8], mut offset: usize) -> Option<(u64, usize)> {
    let mut value = 0_u64;
    for shift in (0..35).step_by(7) {
        let byte = *bytes.get(offset)?;
        offset += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some((value, offset));
        }
    }
    None
}

fn signature_matches(ty: &ExternType, params: &[ValType], results: &[ValType]) -> bool {
    match ty {
        ExternType::Func(func) => func.params() == params && func.results() == results,
        _ => false,
    }
}

fn define_capabilities(linker: &mut Linker<HostState>, capabilities: &CapabilitySet) -> Result<()> {
    if capabilities.contains(Capability::Log) {
        linker
            .func_wrap(
                HOST_MODULE,
                "log",
                |mut caller: Caller<'_, HostState>,
                 ptr: i32,
                 len: i32|
                 -> std::result::Result<i32, wasmi::Error> {
                    host_log(&mut caller, ptr, len)
                },
            )
            .map_err(|error| PluginError::Instantiation(error.to_string()))?;
    }
    if capabilities.contains(Capability::Clock) {
        linker
            .func_wrap(
                HOST_MODULE,
                "clock_ms",
                |mut caller: Caller<'_, HostState>| -> std::result::Result<i64, wasmi::Error> {
                    charge_fuel(&mut caller, CLOCK_FUEL)?;
                    Ok(i64::try_from(caller.data().loaded_at.elapsed().as_millis())
                        .unwrap_or(i64::MAX))
                },
            )
            .map_err(|error| PluginError::Instantiation(error.to_string()))?;
    }
    Ok(())
}

/// Deducts `cost` from the call's remaining fuel, trapping
/// out-of-fuel when the budget cannot cover it. The trap
/// carries the interpreter's own out-of-fuel code, so
/// callers see [`PluginError::FuelExhausted`], not a
/// distinct host failure.
fn charge_fuel(
    caller: &mut Caller<'_, HostState>,
    cost: u64,
) -> std::result::Result<(), wasmi::Error> {
    let remaining = caller.get_fuel()?;
    let Some(left) = remaining.checked_sub(cost) else {
        return Err(TrapCode::OutOfFuel.into());
    };
    caller.set_fuel(left)
}

/// `palim.log`: copies a bounded UTF-8 message out of guest
/// memory. Returns 0 on success, -1 on any invalid input;
/// invalid input never traps the plugin or panics the host.
/// The one trap is fuel: the call is charged for the host
/// work before doing it, sized to the claimed length, so
/// flooding -- valid, invalid-UTF-8, or dropped messages
/// alike -- spends the caller's budget instead of host
/// time.
fn host_log(
    caller: &mut Caller<'_, HostState>,
    ptr: i32,
    len: i32,
) -> std::result::Result<i32, wasmi::Error> {
    let claimed = u64::try_from(len).unwrap_or(0);
    let charged_bytes = claimed.min(u64::try_from(MAX_LOG_MESSAGE_BYTES).unwrap_or(u64::MAX));
    charge_fuel(caller, LOG_FUEL_BASE + charged_bytes * LOG_FUEL_PER_BYTE)?;
    let (Ok(ptr), Ok(len)) = (usize::try_from(ptr), usize::try_from(len)) else {
        return Ok(-1);
    };
    if len > MAX_LOG_MESSAGE_BYTES {
        return Ok(-1);
    }
    /* The cap check comes before the copy: a plugin
     * flooding the log must not make the host allocate and
     * copy every message just to drop it. */
    {
        let state = caller.data_mut();
        if state.log.len() >= MAX_LOG_MESSAGES || state.log_bytes + len > MAX_LOG_BYTES {
            state.dropped_log_messages = state.dropped_log_messages.saturating_add(1);
            return Ok(-1);
        }
    }
    let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
        return Ok(-1);
    };
    let mut buffer = vec![0u8; len];
    if memory.read(&*caller, ptr, &mut buffer).is_err() {
        return Ok(-1);
    }
    let Ok(message) = String::from_utf8(buffer) else {
        return Ok(-1);
    };
    let state = caller.data_mut();
    /* Count and bytes both bound the buffer: empty messages
     * never trip the byte cap, so without the count cap a
     * flood of them grows the vector without limit. */
    if state.log.len() >= MAX_LOG_MESSAGES || state.log_bytes + message.len() > MAX_LOG_BYTES {
        state.dropped_log_messages = state.dropped_log_messages.saturating_add(1);
        return Ok(-1);
    }
    state.log_bytes += message.len();
    state.log.push(message);
    Ok(0)
}

pub fn map_trap(error: &wasmi::Error) -> PluginError {
    if error.as_trap_code() == Some(TrapCode::OutOfFuel) {
        PluginError::FuelExhausted
    } else {
        PluginError::Trap(error.to_string())
    }
}
