//! The capability vocabulary and grant sets.
//!
//! A plugin receives nothing ambiently: no filesystem, no
//! network, no environment, no clock, not even a log sink.
//! Each host function exists only when the manifest requests
//! its capability *and* the caller explicitly grants it.
//! Filesystem, network, and environment access are not in the
//! vocabulary at all, so a manifest asking for them fails
//! validation instead of being silently downgraded.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{PluginError, Result};

/// One host capability a plugin may request and be granted.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    /// `palim.log(ptr, len) -> i32`: append a UTF-8 message
    /// from guest memory to the host log buffer. Charged
    /// against the call's fuel budget, sized to the claimed
    /// message length, before the host copies anything.
    Log,
    /// `palim.clock_ms() -> i64`: monotonic milliseconds since
    /// the plugin was loaded. Not wall-clock time. Charged
    /// a flat fuel cost per call.
    Clock,
}

impl Capability {
    /// Manifest spelling of this capability.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Clock => "clock",
        }
    }

    /// Parses a manifest capability name.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::InvalidManifest`] for any name
    /// outside the vocabulary, including `filesystem`,
    /// `network`, and `environment`.
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "log" => Ok(Self::Log),
            "clock" => Ok(Self::Clock),
            other => Err(PluginError::InvalidManifest(format!(
                "unknown capability {other:?}"
            ))),
        }
    }

    /// Every capability in the vocabulary.
    pub const ALL: [Self; 2] = [Self::Log, Self::Clock];
}

/// A set of capabilities, requested by a manifest or granted
/// by the caller. Grants are explicit: the empty set is the
/// default and means a pure-computation plugin.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CapabilitySet(BTreeSet<Capability>);

impl CapabilitySet {
    /// The empty set: no host functions at all.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Builds a set from explicit grants.
    #[must_use]
    pub fn granted(capabilities: impl IntoIterator<Item = Capability>) -> Self {
        Self(capabilities.into_iter().collect())
    }

    /// Whether this set contains `capability`.
    #[must_use]
    pub fn contains(&self, capability: Capability) -> bool {
        self.0.contains(&capability)
    }

    /// Capabilities in this set, in vocabulary order.
    pub fn iter(&self) -> impl Iterator<Item = Capability> + '_ {
        self.0.iter().copied()
    }

    /// Names in this set, for display and serialization.
    #[must_use]
    pub fn names(&self) -> Vec<&'static str> {
        self.iter().map(Capability::as_str).collect()
    }

    pub(crate) fn insert(&mut self, capability: Capability) -> bool {
        self.0.insert(capability)
    }

    /// Checks every requested capability is granted here.
    ///
    /// # Errors
    ///
    /// Returns [`PluginError::CapabilityNotGranted`] naming
    /// the first ungranted request.
    pub fn check_grants(&self, requested: &Self) -> Result<()> {
        for capability in requested.iter() {
            if !self.contains(capability) {
                return Err(PluginError::CapabilityNotGranted(
                    capability.as_str().to_owned(),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Capability, CapabilitySet};

    #[test]
    fn ambient_access_is_not_in_the_vocabulary() {
        for name in ["filesystem", "fs", "network", "environment", "env", ""] {
            assert!(Capability::parse(name).is_err(), "{name}");
        }
        assert_eq!(Capability::parse("log").unwrap(), Capability::Log);
    }

    #[test]
    fn ungranted_request_is_named() {
        let requested = CapabilitySet::granted([Capability::Clock]);
        let error = CapabilitySet::none().check_grants(&requested);
        assert!(error.unwrap_err().to_string().contains("clock"));
    }
}
