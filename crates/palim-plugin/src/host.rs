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

use serde::{Deserialize, Serialize};
use wasmi::core::ValType;
use wasmi::{
    Caller, Config, Engine, Extern, ExternType, Linker, Module, StackLimits, Store, StoreLimits,
    StoreLimitsBuilder, Val,
};

use crate::capability::{Capability, CapabilitySet};
use crate::manifest::Manifest;
use crate::policy::{MAX_LOG_BYTES, MAX_LOG_MESSAGES, MAX_LOG_MESSAGE_BYTES, MAX_MODULE_BYTES};
use crate::{PluginError, Result};

/// Host import module name for capability functions.
pub const HOST_MODULE: &str = "palim";

/// A scalar value passed to or returned from a plugin export.
/// Reference and vector types are deliberately not part of
/// the host ABI.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginValue {
    /// 32-bit integer.
    I32 {
        /// The value.
        value: i32,
    },
    /// 64-bit integer.
    I64 {
        /// The value.
        value: i64,
    },
    /// 32-bit float.
    F32 {
        /// The value.
        value: f32,
    },
    /// 64-bit float.
    F64 {
        /// The value.
        value: f64,
    },
}

impl PluginValue {
    fn to_val(self) -> Val {
        match self {
            Self::I32 { value } => Val::I32(value),
            Self::I64 { value } => Val::I64(value),
            Self::F32 { value } => Val::F32(value.into()),
            Self::F64 { value } => Val::F64(value.into()),
        }
    }

    fn from_val(value: &Val) -> Result<Self> {
        match value {
            Val::I32(value) => Ok(Self::I32 { value: *value }),
            Val::I64(value) => Ok(Self::I64 { value: *value }),
            Val::F32(value) => Ok(Self::F32 {
                value: f32::from(*value),
            }),
            Val::F64(value) => Ok(Self::F64 {
                value: f64::from(*value),
            }),
            _ => Err(PluginError::InvalidCall(
                "plugin returned a non-scalar value".to_owned(),
            )),
        }
    }

    const fn matches(self, ty: ValType) -> bool {
        matches!(
            (self, ty),
            (Self::I32 { .. }, ValType::I32)
                | (Self::I64 { .. }, ValType::I64)
                | (Self::F32 { .. }, ValType::F32)
                | (Self::F64 { .. }, ValType::F64)
        )
    }
}

/// Host-side state reachable from capability functions.
struct HostState {
    limits: StoreLimits,
    log: Vec<String>,
    log_bytes: usize,
    dropped_log_messages: usize,
    loaded_at: Instant,
}

/// One loaded, instantiated plugin.
pub struct Plugin {
    manifest: Manifest,
    granted: CapabilitySet,
    store: Store<HostState>,
    instance: wasmi::Instance,
    exports: Vec<String>,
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

        let engine = Engine::new(&engine_config());
        let module = Module::new(&engine, wasm)
            .map_err(|error| PluginError::InvalidModule(error.to_string()))?;
        audit_imports(&module, &manifest.capabilities)?;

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
            .instantiate(&mut store, &module)
            .and_then(|instance| instance.start(&mut store))
            .map_err(|error| map_trap(&error))?;

        let mut exports: Vec<String> = module
            .exports()
            .filter(|export| matches!(export.ty(), ExternType::Func(_)))
            .map(|export| export.name().to_owned())
            .collect();
        exports.sort();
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
        self.store
            .set_fuel(self.manifest.limits.fuel_per_call)
            .map_err(|error| PluginError::Trap(error.to_string()))?;
        func.call(&mut self.store, &inputs, &mut outputs)
            .map_err(|error| map_trap(&error))?;
        outputs.iter().map(PluginValue::from_val).collect()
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
    // One memory, 32-bit addressing, no SIMD or tail calls:
    // the smallest surface that runs ordinary extensions.
    config.wasm_multi_memory(false);
    config.wasm_memory64(false);
    // SIMD is compiled out (the wasmi `simd` feature is off).
    config.wasm_tail_call(false);
    if let Ok(stack) = StackLimits::new(512, 16_384, 256) {
        config.set_stack_limits(stack);
    }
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
                |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> i32 {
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
                |caller: Caller<'_, HostState>| -> i64 {
                    i64::try_from(caller.data().loaded_at.elapsed().as_millis()).unwrap_or(i64::MAX)
                },
            )
            .map_err(|error| PluginError::Instantiation(error.to_string()))?;
    }
    Ok(())
}

/// `palim.log`: copies a bounded UTF-8 message out of guest
/// memory. Returns 0 on success, -1 on any invalid input;
/// invalid input never traps the plugin or panics the host.
fn host_log(caller: &mut Caller<'_, HostState>, ptr: i32, len: i32) -> i32 {
    let (Ok(ptr), Ok(len)) = (usize::try_from(ptr), usize::try_from(len)) else {
        return -1;
    };
    if len > MAX_LOG_MESSAGE_BYTES {
        return -1;
    }
    let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
        return -1;
    };
    let mut buffer = vec![0u8; len];
    if memory.read(&*caller, ptr, &mut buffer).is_err() {
        return -1;
    }
    let Ok(message) = String::from_utf8(buffer) else {
        return -1;
    };
    let state = caller.data_mut();
    /* Count and bytes both bound the buffer: empty messages
     * never trip the byte cap, so without the count cap a
     * flood of them grows the vector without limit. */
    if state.log.len() >= MAX_LOG_MESSAGES || state.log_bytes + message.len() > MAX_LOG_BYTES {
        state.dropped_log_messages = state.dropped_log_messages.saturating_add(1);
        return -1;
    }
    state.log_bytes += message.len();
    state.log.push(message);
    0
}

fn map_trap(error: &wasmi::Error) -> PluginError {
    if error.as_trap_code() == Some(wasmi::core::TrapCode::OutOfFuel) {
        PluginError::FuelExhausted
    } else {
        PluginError::Trap(error.to_string())
    }
}
