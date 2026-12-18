#![no_main]
// Copyright 2026 Scheherazade
// SPDX-License-Identifier: Apache-2.0

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(sql) = std::str::from_utf8(data) else {
        return;
    };
    // The read guard is a security boundary: hostile statement
    // text must be classified, never crash the classifier.
    if palim_db::check_read_statement(sql).is_ok() {
        // An accepted read is one statement, by construction.
        assert!(palim_db::check_single_statement(sql).is_ok());
    }
    let _ = palim_db::check_write_statement(sql);
    let _ = palim_db::check_single_statement(sql);
});
