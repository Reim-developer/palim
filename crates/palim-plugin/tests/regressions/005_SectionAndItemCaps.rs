//! Regression 005: load work was bounded only by module
//! bytes, so declared counts amplified it -- millions of
//! three-byte custom sections, or a million declared
//! functions in a few megabytes, cost seconds and large
//! allocations to translate before any fuel budget exists.
//! Section count and total declared items are now capped
//! from the section headers, before translation.

use palim_plugin::{CapabilitySet, Manifest, Plugin, MAX_DECLARED_ITEMS, MAX_SECTIONS};

fn manifest() -> Manifest {
    Manifest::parse(r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#).unwrap()
}

fn leb(mut value: u64, out: &mut Vec<u8>) {
    loop {
        let byte = u8::try_from(value & 0x7f).unwrap();
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// One section whose payload is only a declared item count:
/// enough for the shape audit, truncated for the parser.
fn count_section(id: u8, count: u64, out: &mut Vec<u8>) {
    let mut payload = Vec::new();
    leb(count, &mut payload);
    out.push(id);
    leb(u64::try_from(payload.len()).unwrap(), out);
    out.extend_from_slice(&payload);
}

fn header() -> Vec<u8> {
    b"\0asm\x01\0\0\0".to_vec()
}

#[test]
fn custom_section_flood_is_refused() {
    let mut wasm = header();
    for _ in 0..=MAX_SECTIONS {
        /* Custom section, one payload byte: empty name. */
        wasm.extend_from_slice(&[0, 1, 0]);
    }
    let error = Plugin::load(manifest(), &wasm, &CapabilitySet::none())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("sections"), "{error}");

    /* Exactly at the cap still loads. */
    let mut wasm = header();
    for _ in 0..MAX_SECTIONS {
        wasm.extend_from_slice(&[0, 1, 0]);
    }
    assert!(Plugin::load(manifest(), &wasm, &CapabilitySet::none()).is_ok());
}

#[test]
fn declared_item_flood_is_refused_before_translation() {
    /* One section declaring over the total cap. The payload
     * is truncated, so a parser-first load would report a
     * truncation error; the shape audit reports the cap. */
    let mut wasm = header();
    count_section(1, MAX_DECLARED_ITEMS + 1, &mut wasm);
    let error = Plugin::load(manifest(), &wasm, &CapabilitySet::none())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("items"), "{error}");

    /* Counts sum across sections: function and code
     * sections each under the cap, together over it. */
    let mut wasm = header();
    count_section(3, MAX_DECLARED_ITEMS / 2 + 1, &mut wasm);
    count_section(10, MAX_DECLARED_ITEMS / 2 + 1, &mut wasm);
    let error = Plugin::load(manifest(), &wasm, &CapabilitySet::none())
        .err()
        .unwrap()
        .to_string();
    assert!(error.contains("items"), "{error}");
}
