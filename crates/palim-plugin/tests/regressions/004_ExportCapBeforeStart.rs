//! Regression 004: export count and name-byte caps were
//! checked after instantiation, so a module over the cap
//! still ran its start function before being refused. The
//! caps are now audited on the translated module, before
//! instantiation: a refused module never executes.

use palim_plugin::{CapabilitySet, Manifest, Plugin, PluginError, MAX_EXPORTS};

#[test]
fn export_flood_is_refused_before_the_start_function_runs() {
    /* The start function spins forever. If it ran, loading
     * would end in fuel exhaustion; refused up front, it
     * ends in the export cap instead. */
    let mut wat = String::from("(module (func $spin (loop (br 0))) (start $spin)");
    for index in 0..=MAX_EXPORTS {
        wat.push_str(&format!(" (func (export \"f{index}\"))"));
    }
    wat.push(')');
    let manifest = Manifest::parse(
        r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm",
            "limits":{"fuel_per_call":100000}}"#,
    )
    .unwrap();
    let wasm = wat::parse_str(&wat).unwrap();
    let result = Plugin::load(manifest, &wasm, &CapabilitySet::none());
    assert!(
        matches!(result, Err(PluginError::InvalidModule(_))),
        "export cap must refuse the module before its start function runs"
    );
}
