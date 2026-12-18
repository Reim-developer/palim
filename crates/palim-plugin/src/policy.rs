//! Resource limits for one plugin instance.
//!
//! Defaults are sized for an editor extension: enough memory
//! and execution for real work, small enough that a hostile
//! or broken plugin cannot stall or exhaust the editor. A
//! manifest may ask for less, or somewhat more, but never
//! past the hard ceilings, and never zero.

use serde::{Deserialize, Serialize};

use crate::{PluginError, Result};

/// Default linear-memory cap: 16 MiB.
pub const DEFAULT_MEMORY_BYTES: usize = 16 * 1024 * 1024;
/// Hard linear-memory ceiling: 64 MiB.
pub const MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
/// Default fuel per call. Fuel is wasmi's execution meter;
/// it is also the time bound, because the interpreter cannot
/// be interrupted mid-call by a wall clock.
pub const DEFAULT_FUEL_PER_CALL: u64 = 10_000_000;
/// Hard fuel ceiling per call.
pub const MAX_FUEL_PER_CALL: u64 = 100_000_000;
/// Largest module accepted: 8 MiB of WebAssembly bytes.
pub const MAX_MODULE_BYTES: usize = 8 * 1024 * 1024;
/// Largest manifest accepted: 64 KiB of JSON.
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Most entries kept in the host log buffer, by bytes.
pub const MAX_LOG_BYTES: usize = 64 * 1024;
/// Most messages kept in the host log buffer, by count.
///
/// The byte cap alone does not bound the buffer: empty
/// messages cost no bytes, so a plugin logging empty strings
/// in a loop could grow the message vector without limit.
pub const MAX_LOG_MESSAGES: usize = 1024;
/// Longest single log message accepted from guest memory.
pub const MAX_LOG_MESSAGE_BYTES: usize = 4 * 1024;
/// Most bytes in one text-convention call, each direction.
///
/// The cap is independent of the
/// memory limit: a plugin with 64 MiB of memory still cannot
/// make the host copy an unbounded result out of it.
pub const MAX_PLUGIN_BYTES: usize = 1024 * 1024;
/// Most sections one module may declare, custom sections
/// included.
///
/// The module byte cap alone does not bound load work: an
/// 8 MiB module of three-byte custom sections declares
/// millions of sections for the parser to walk. Real
/// modules declare a dozen known sections and a handful of
/// custom ones.
pub const MAX_SECTIONS: usize = 1_024;
/// Most items one module may declare in total across its
/// vector sections (types, imports, functions, tables,
/// memories, globals, exports, elements, code, data).
///
/// Declared counts drive translation work and allocation
/// before any fuel budget exists: a 4 MiB module declaring
/// a million empty functions costs seconds and hundreds of
/// megabytes to translate. The cap is checked from the
/// section headers, before translation, and is generous
/// for an editor extension: a function counts twice (its
/// function-section and code-section entries), so this
/// still admits on the order of a hundred thousand
/// functions.
pub const MAX_DECLARED_ITEMS: u64 = 200_000;

/// Effective limits for one plugin.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Limits {
    /// Linear-memory cap in bytes.
    pub memory_bytes: usize,
    /// Fuel granted to each call, including instantiation.
    pub fuel_per_call: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: DEFAULT_MEMORY_BYTES,
            fuel_per_call: DEFAULT_FUEL_PER_CALL,
        }
    }
}

/// Manifest-requested limit overrides. Unknown fields are
/// rejected by the manifest parser.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitOverrides {
    /// Requested linear-memory cap in bytes.
    pub memory_bytes: Option<usize>,
    /// Requested fuel per call.
    pub fuel_per_call: Option<u64>,
}

impl Limits {
    /// Resolves manifest overrides against the hard ceilings.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::InvalidManifest`] for a zero or
    /// over-ceiling request. Requests are rejected, never
    /// silently clamped, so a plugin author learns the bound.
    pub fn resolve(overrides: LimitOverrides) -> Result<Self> {
        let memory_bytes = overrides.memory_bytes.unwrap_or(DEFAULT_MEMORY_BYTES);
        if memory_bytes == 0 || memory_bytes > MAX_MEMORY_BYTES {
            return Err(PluginError::InvalidManifest(format!(
                "limits.memory_bytes must be between 1 and {MAX_MEMORY_BYTES}"
            )));
        }
        // Memory is page-granular; round the cap up to whole
        // 64 KiB pages so a small request still allows one.
        let memory_bytes = memory_bytes.next_multiple_of(64 * 1024);
        let fuel_per_call = overrides.fuel_per_call.unwrap_or(DEFAULT_FUEL_PER_CALL);
        if fuel_per_call == 0 || fuel_per_call > MAX_FUEL_PER_CALL {
            return Err(PluginError::InvalidManifest(format!(
                "limits.fuel_per_call must be between 1 and {MAX_FUEL_PER_CALL}"
            )));
        }
        Ok(Self {
            memory_bytes,
            fuel_per_call,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{LimitOverrides, Limits, MAX_FUEL_PER_CALL, MAX_MEMORY_BYTES};

    #[test]
    fn overrides_are_bounded_not_clamped() {
        assert!(Limits::resolve(LimitOverrides {
            memory_bytes: Some(0),
            fuel_per_call: None,
        })
        .is_err());
        assert!(Limits::resolve(LimitOverrides {
            memory_bytes: Some(MAX_MEMORY_BYTES + 1),
            fuel_per_call: None,
        })
        .is_err());
        assert!(Limits::resolve(LimitOverrides {
            memory_bytes: None,
            fuel_per_call: Some(MAX_FUEL_PER_CALL + 1),
        })
        .is_err());
        let small = Limits::resolve(LimitOverrides {
            memory_bytes: Some(1),
            fuel_per_call: Some(1),
        })
        .unwrap();
        assert_eq!(small.memory_bytes, 64 * 1024);
    }
}
