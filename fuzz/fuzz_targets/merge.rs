#![no_main]
// Copyright 2026 Scheherazade
// SPDX-License-Identifier: Apache-2.0

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // Three NUL-separated documents: base, ours, theirs.
    let text = String::from_utf8_lossy(data);
    let mut parts = text.splitn(3, '\0');
    let base = parts.next().unwrap_or("");
    let ours = parts.next().unwrap_or("");
    let theirs = parts.next().unwrap_or("");
    if let Ok(outcome) = palim_core::merge3(base, ours, theirs, palim_core::MergeOptions::default())
    {
        // A clean merge must be readable end to end.
        let _ = outcome.render_clean();
        let resolutions = vec![palim_core::Resolution::Ours; outcome.conflict_count()];
        let _ = outcome.resolve(&resolutions);
    }

    // Piece-table edits at hostile positions must error, not panic.
    let mut table = palim_core::PieceTable::from_text(base);
    let pos = data.first().copied().unwrap_or(0) as usize;
    let _ = table.insert(pos, ours);
    let _ = table.delete(pos..pos.saturating_add(theirs.len()));
    let _ = table.text();
    table.undo();
    table.redo();
    let _ = table.text();
});
