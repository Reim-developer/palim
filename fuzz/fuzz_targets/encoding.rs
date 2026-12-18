#![no_main]
// Copyright 2026 Scheherazade
// SPDX-License-Identifier: Apache-2.0

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let (encoding, _detection) = palim_core::detect(data);
    // Decoding hostile bytes must never panic, whatever the
    // detected encoding claims the bytes are.
    let (text, _lossy) = encoding.decode(data);
    if encoding == palim_core::TextEncoding::Utf8 {
        if let Ok(original) = std::str::from_utf8(data) {
            assert_eq!(text, original);
        }
    }
    let _ = palim_core::LineEnding::detect(&String::from_utf8_lossy(data));
});
