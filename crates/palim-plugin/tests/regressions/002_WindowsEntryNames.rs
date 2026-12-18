//! Regression 002: the manifest entry check stopped traversal
//! and drive prefixes but not the other Windows aliases: a
//! trailing dot or space (stripped there, naming another
//! file), a colon in any segment (an NTFS alternate data
//! stream), or a reserved device stem (`CON.wasm`). An entry
//! accepted on Linux must name the same file on Windows.

use palim_plugin::Manifest;

fn manifest(entry: &str) -> String {
    format!(r#"{{"name":"demo","version":"0.1.0","api":1,"entry":"{entry}"}}"#)
}

#[test]
fn windows_alias_entries_are_rejected() {
    for entry in [
        "plugin.wasm.",
        "plugin.wasm ",
        "dir./plugin.wasm",
        "dir /plugin.wasm",
        "plugin.wasm:hidden",
        "dir:stream/plugin.wasm",
        "CON.wasm",
        "con.wasm",
        "nul/plugin.wasm",
        "dir/COM1.wasm",
        "lpt9.wasm",
        "aux .wasm",
        "prn/plugin.wasm",
    ] {
        assert!(
            Manifest::parse(&manifest(entry)).is_err(),
            "accepted: {entry}"
        );
    }
}

#[test]
fn ordinary_entries_still_parse() {
    for entry in [
        "plugin.wasm",
        "dir/plugin.wasm",
        "console.wasm",
        "con-artist.wasm",
        "com10.wasm",
        "auxiliary/plugin.wasm",
        "my plugin.wasm",
    ] {
        assert!(
            Manifest::parse(&manifest(entry)).is_ok(),
            "rejected: {entry}"
        );
    }
}
