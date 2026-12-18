//! Plugin manifest parsing and validation.
//!
//! The manifest is JSON, size-capped before parsing, with
//! unknown fields rejected: a misspelled capability or limit
//! must fail loudly instead of being ignored.

use serde::Deserialize;

use crate::capability::{Capability, CapabilitySet};
use crate::policy::{LimitOverrides, Limits, MAX_MANIFEST_BYTES};
use crate::{PluginError, Result};

/// Host API version this build implements. A manifest naming
/// any other version is rejected before its module is read.
pub const SUPPORTED_API: u32 = 1;

/// A validated plugin manifest.
#[derive(Clone, Debug)]
pub struct Manifest {
    /// Plugin name: lowercase ASCII, digits, `-`, `_`.
    pub name: String,
    /// Plugin version, `major.minor.patch`.
    pub version: String,
    /// Entry module path, relative to the plugin directory.
    pub entry: String,
    /// Capabilities the plugin requests. Each must also be
    /// granted by the caller before loading.
    pub capabilities: CapabilitySet,
    /// Effective resource limits.
    pub limits: Limits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    name: String,
    version: String,
    api: u32,
    entry: String,
    #[serde(default)]
    capabilities: Vec<String>,
    #[serde(default)]
    limits: LimitOverrides,
}

impl Manifest {
    /// Parses and validates a manifest from JSON text.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::InvalidManifest`] for oversized
    /// input, malformed JSON, unknown fields, an unsupported
    /// API version, an invalid name or version, an entry path
    /// that is absolute or escapes the plugin directory, an
    /// unknown or duplicated capability, and out-of-bound
    /// limit overrides.
    pub fn parse(json: &str) -> Result<Self> {
        if json.len() > MAX_MANIFEST_BYTES {
            return Err(PluginError::InvalidManifest(format!(
                "manifest exceeds {MAX_MANIFEST_BYTES} bytes"
            )));
        }
        let raw: RawManifest = serde_json::from_str(json)
            .map_err(|error| PluginError::InvalidManifest(error.to_string()))?;
        if raw.api != SUPPORTED_API {
            return Err(PluginError::InvalidManifest(format!(
                "api {} is not supported (this host implements api {SUPPORTED_API})",
                raw.api
            )));
        }
        validate_name(&raw.name)?;
        validate_version(&raw.version)?;
        validate_entry(&raw.entry)?;
        let mut capabilities = CapabilitySet::none();
        for name in &raw.capabilities {
            let capability = Capability::parse(name)?;
            if !capabilities.insert(capability) {
                return Err(PluginError::InvalidManifest(format!(
                    "capability {name:?} is listed twice"
                )));
            }
        }
        Ok(Self {
            name: raw.name,
            version: raw.version,
            entry: raw.entry,
            capabilities,
            limits: Limits::resolve(raw.limits)?,
        })
    }
}

fn validate_name(name: &str) -> Result<()> {
    let valid = (2..=64).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        });
    if valid {
        Ok(())
    } else {
        Err(PluginError::InvalidManifest(format!(
            "name {name:?} must be 2-64 lowercase ASCII letters, digits, '-' or '_'"
        )))
    }
}

fn validate_version(version: &str) -> Result<()> {
    let mut parts = version.split('.');
    let valid = (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            !part.is_empty()
                && part.len() <= 6
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
        })
    }) && parts.next().is_none();
    if valid {
        Ok(())
    } else {
        Err(PluginError::InvalidManifest(format!(
            "version {version:?} must be major.minor.patch"
        )))
    }
}

fn validate_entry(entry: &str) -> Result<()> {
    // Relative, forward-slash, no traversal, a .wasm file.
    // The loader additionally canonicalizes and checks
    // containment, which is what stops symlink escapes; this
    // check keeps the manifest itself honest and portable.
    // Every segment must also name itself on Windows: no
    // trailing dot or space (stripped there, so `plugin.wasm.`
    // and `dir /plugin.wasm` alias another file), no colon
    // (drive prefix or NTFS alternate data stream,
    // `plugin.wasm:hidden`), and no reserved device stem
    // (`CON.wasm`, `nul/plugin.wasm`). The Git path validator
    // carries the same rule; the two are kept in step by
    // their tests.
    let valid = !entry.is_empty()
        && entry.len() <= 256
        && !entry.starts_with('/')
        && !entry.contains('\\')
        && !entry.contains('\0')
        && entry.to_ascii_lowercase().ends_with(".wasm")
        && entry.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && windows_segment_ok(part)
        });
    if valid {
        Ok(())
    } else {
        Err(PluginError::InvalidManifest(format!(
            "entry {entry:?} must be a relative .wasm path inside the plugin directory"
        )))
    }
}

/// Whether one entry segment names itself on Windows too;
/// see [`validate_entry`] for the rules.
fn windows_segment_ok(segment: &str) -> bool {
    if segment.ends_with('.') || segment.ends_with(' ') || segment.contains(':') {
        return false;
    }
    let stem = segment.split('.').next().unwrap_or(segment);
    let stem = stem.trim_end_matches(['.', ' ']);
    !matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(test)]
mod tests {
    use super::Manifest;

    fn manifest(extra: &str) -> String {
        format!(r#"{{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm"{extra}}}"#)
    }

    #[test]
    fn accepts_a_minimal_manifest() {
        let parsed = Manifest::parse(&manifest("")).unwrap();
        assert_eq!(parsed.name, "demo");
        assert!(parsed.capabilities.iter().next().is_none());
    }

    #[test]
    fn rejects_hostile_and_malformed_manifests() {
        for json in [
            manifest(r#","capabilities":["filesystem"]"#),
            manifest(r#","capabilities":["log","log"]"#),
            manifest(r#","unknown_field":true"#),
            manifest(r#","limits":{"memory_bytes":999999999}"#),
            r#"{"name":"Demo","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#.to_owned(),
            r#"{"name":"demo","version":"1.0","api":1,"entry":"plugin.wasm"}"#.to_owned(),
            r#"{"name":"demo","version":"0.1.0","api":2,"entry":"plugin.wasm"}"#.to_owned(),
            r#"{"name":"demo","version":"0.1.0","api":1,"entry":"../evil.wasm"}"#.to_owned(),
            r#"{"name":"demo","version":"0.1.0","api":1,"entry":"/etc/evil.wasm"}"#.to_owned(),
            r#"{"name":"demo","version":"0.1.0","api":1,"entry":"C:/evil.wasm"}"#.to_owned(),
            r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wat"}"#.to_owned(),
            "not json".to_owned(),
            "{}".to_owned(),
        ] {
            assert!(Manifest::parse(&json).is_err(), "{json}");
        }
    }
}
