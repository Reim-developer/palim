#![no_main]
// Copyright 2026 Scheherazade
// SPDX-License-Identifier: Apache-2.0

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Manifest JSON and Wasm bytes are both untrusted input.
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = palim_plugin::Manifest::parse(text);
    }
    if let Ok(manifest) = palim_plugin::Manifest::parse(
        r#"{"name":"fuzz","version":"0.1.0","api":1,"entry":"fuzz.wasm"}"#,
    ) {
        let granted = palim_plugin::CapabilitySet::default();
        let _ = palim_plugin::Plugin::load(manifest, data, &granted);
    }
});
