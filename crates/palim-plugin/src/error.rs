//! Errors returned by the plugin host.

use std::fmt;

/// A plugin failure. Messages name the rejected manifest field,
/// import, or limit; they never echo module bytes.
#[derive(Debug)]
pub enum PluginError {
    /// The manifest is malformed or fails validation.
    InvalidManifest(String),
    /// The manifest requests a capability the caller did not
    /// explicitly grant.
    CapabilityNotGranted(String),
    /// The module imports something outside the granted
    /// capability surface.
    ForbiddenImport(String),
    /// The module bytes are not a valid WebAssembly module, or
    /// exceed a size limit.
    InvalidModule(String),
    /// Instantiation or the start function failed.
    Instantiation(String),
    /// The call named a missing or mistyped export.
    InvalidCall(String),
    /// The plugin trapped during a call.
    Trap(String),
    /// The plugin exhausted its fuel budget for one call.
    FuelExhausted,
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidManifest(reason) => {
                write!(f, "invalid plugin manifest: {reason}")
            }
            Self::CapabilityNotGranted(capability) => write!(
                f,
                "plugin requests capability {capability:?}, which was not granted"
            ),
            Self::ForbiddenImport(import) => {
                write!(f, "plugin import {import} is not available")
            }
            Self::InvalidModule(reason) => {
                write!(f, "invalid plugin module: {reason}")
            }
            Self::Instantiation(reason) => {
                write!(f, "plugin failed to start: {reason}")
            }
            Self::InvalidCall(reason) => write!(f, "invalid plugin call: {reason}"),
            Self::Trap(reason) => write!(f, "plugin trapped: {reason}"),
            Self::FuelExhausted => {
                write!(f, "plugin exhausted its execution budget")
            }
        }
    }
}

impl std::error::Error for PluginError {}

/// Plugin host result type.
pub type Result<T> = std::result::Result<T, PluginError>;
