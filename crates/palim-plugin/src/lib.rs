#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Capability-sandboxed WebAssembly plugin host for Palim.
//!
//! A plugin is a binary WebAssembly module plus a JSON
//! [`Manifest`]. It runs in wasmi, a pure-Rust interpreter
//! with fuel metering and store resource limits, and it
//! receives nothing ambiently: no filesystem, no network, no
//! environment, no WASI. The only host functions that exist
//! are the capabilities the manifest requests *and* the
//! caller explicitly grants; every import is audited by name
//! and signature before instantiation. Memory, table size,
//! stack, module size, and per-call fuel are all bounded,
//! and a manifest may only tighten those bounds within hard
//! ceilings. Scalar calls carry scalars; byte and text
//! payloads use the bounded guest-memory convention of
//! [`Plugin::call_text`], with an explicit guest allocator
//! and a hard cap in each direction.

//! # Example
//!
//! ```
//! use palim_plugin::Manifest;
//!
//! let manifest = Manifest::parse(
//!     r#"{"name":"demo","version":"0.1.0","api":1,"entry":"demo.wasm"}"#,
//! )
//! .unwrap();
//! assert_eq!(manifest.name, "demo");
//! assert!(manifest.capabilities.names().is_empty());
//! ```

mod capability;
mod error;
mod host;
mod manifest;
mod policy;
mod text;
mod value;

pub use capability::{Capability, CapabilitySet};
pub use error::{PluginError, Result};
pub use host::{Plugin, HOST_MODULE, MAX_EXPORTS, MAX_EXPORT_NAME_BYTES};
pub use manifest::{Manifest, SUPPORTED_API};
pub use policy::{
    LimitOverrides, Limits, DEFAULT_FUEL_PER_CALL, DEFAULT_MEMORY_BYTES, MAX_DECLARED_ITEMS,
    MAX_FUEL_PER_CALL, MAX_LOG_BYTES, MAX_LOG_MESSAGES, MAX_LOG_MESSAGE_BYTES, MAX_MANIFEST_BYTES,
    MAX_MEMORY_BYTES, MAX_MODULE_BYTES, MAX_PLUGIN_BYTES, MAX_SECTIONS,
};
pub use text::{ALLOC_EXPORT, FREE_EXPORT};
pub use value::PluginValue;
