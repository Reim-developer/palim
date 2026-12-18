//! Host behavior against real modules assembled from WAT in
//! the test, including hostile modules that must not escape,
//! exhaust, or hang the host.

use palim_plugin::{Capability, CapabilitySet, Manifest, Plugin, PluginError, PluginValue};

fn manifest(capabilities: &str, limits: &str) -> Manifest {
    Manifest::parse(&format!(
        r#"{{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm",
            "capabilities":[{capabilities}],"limits":{{{limits}}}}}"#
    ))
    .unwrap()
}

fn load(wat: &str, capabilities: &str, granted: &CapabilitySet) -> Result<Plugin, PluginError> {
    let wasm = wat::parse_str(wat).unwrap();
    Plugin::load(manifest(capabilities, ""), &wasm, granted)
}

const ADD: &str = r#"
(module
  (func (export "add") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    i32.add))
"#;

#[test]
fn pure_computation_plugin_needs_no_grants() {
    let mut plugin = load(ADD, "", &CapabilitySet::none()).unwrap();
    assert_eq!(plugin.exports(), ["add"]);
    let result = plugin
        .call(
            "add",
            &[
                PluginValue::I32 { value: 19 },
                PluginValue::I32 { value: 23 },
            ],
        )
        .unwrap();
    assert_eq!(result, [PluginValue::I32 { value: 42 }]);
    // Wrong arity, wrong type, and missing exports are errors,
    // not traps.
    assert!(plugin
        .call("add", &[PluginValue::I32 { value: 1 }])
        .is_err());
    assert!(plugin
        .call(
            "add",
            &[PluginValue::I64 { value: 1 }, PluginValue::I64 { value: 2 },],
        )
        .is_err());
    assert!(plugin.call("missing", &[]).is_err());
}

#[test]
fn requested_capability_must_be_granted() {
    let wat = r#"
    (module
      (import "palim" "clock_ms" (func $clock (result i64)))
      (func (export "now") (result i64) call $clock))
    "#;
    // Requested but not granted: refused before instantiation.
    let refused = load(wat, r#""clock""#, &CapabilitySet::none());
    assert!(matches!(refused, Err(PluginError::CapabilityNotGranted(_))));
    // Granted: the host function is there.
    let granted = CapabilitySet::granted([Capability::Clock]);
    let mut plugin = load(wat, r#""clock""#, &granted).unwrap();
    let result = plugin.call("now", &[]).unwrap();
    assert!(matches!(result[0], PluginValue::I64 { value } if value >= 0));
    // A grant the manifest does not request exposes nothing:
    // the import audit still rejects the unrequested import.
    let unrequested = load(wat, "", &granted);
    assert!(matches!(unrequested, Err(PluginError::ForbiddenImport(_))));
}

#[test]
fn wasi_and_foreign_imports_are_rejected_by_name() {
    for wat in [
        // WASI filesystem access.
        r#"(module (import "wasi_snapshot_preview1" "fd_write"
             (func (param i32 i32 i32 i32) (result i32))))"#,
        // WASI environment access.
        r#"(module (import "wasi_snapshot_preview1" "environ_get"
             (func (param i32 i32) (result i32))))"#,
        // An imported memory is ambient authority too.
        r#"(module (import "env" "memory" (memory 1)))"#,
        // Right name, wrong signature.
        r#"(module (import "palim" "log" (func (param i32))))"#,
        // Unknown host function.
        r#"(module (import "palim" "read_file" (func (result i32))))"#,
    ] {
        let granted = CapabilitySet::granted([Capability::Log, Capability::Clock]);
        let result = load(wat, r#""log","clock""#, &granted);
        assert!(
            matches!(result, Err(PluginError::ForbiddenImport(_))),
            "{wat}"
        );
    }
}

#[test]
fn log_capability_copies_bounded_utf8() {
    let wat = r#"
    (module
      (import "palim" "log" (func $log (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "hello from plugin")
      (func (export "greet") (result i32)
        i32.const 0
        i32.const 17
        call $log)
      (func (export "shout") (result i32)
        ;; Out-of-bounds pointer: status -1, no trap.
        i32.const 999999
        i32.const 10
        call $log)
      (func (export "flood") (result i32)
        ;; Oversized message: status -1, no trap.
        i32.const 0
        i32.const 100000
        call $log))
    "#;
    let granted = CapabilitySet::granted([Capability::Log]);
    let mut plugin = load(wat, r#""log""#, &granted).unwrap();
    assert_eq!(
        plugin.call("greet", &[]).unwrap(),
        [PluginValue::I32 { value: 0 }]
    );
    assert_eq!(plugin.take_log(), ["hello from plugin"]);
    assert_eq!(
        plugin.call("shout", &[]).unwrap(),
        [PluginValue::I32 { value: -1 }]
    );
    assert_eq!(
        plugin.call("flood", &[]).unwrap(),
        [PluginValue::I32 { value: -1 }]
    );
    assert!(plugin.take_log().is_empty());
}

#[test]
fn infinite_loop_exhausts_fuel_instead_of_hanging() {
    let wat = r#"
    (module
      (func (export "spin") (loop (br 0)))
      (func (export "answer") (result i32) i32.const 42))
    "#;
    let wasm = wat::parse_str(wat).unwrap();
    let mut plugin = Plugin::load(
        manifest("", r#""fuel_per_call":100000"#),
        &wasm,
        &CapabilitySet::none(),
    )
    .unwrap();
    assert!(matches!(
        plugin.call("spin", &[]),
        Err(PluginError::FuelExhausted)
    ));
    // Still usable afterwards, under a fresh budget.
    assert_eq!(
        plugin.call("answer", &[]).unwrap(),
        [PluginValue::I32 { value: 42 }]
    );
}

#[test]
fn memory_growth_is_capped() {
    let wat = r#"
    (module
      (memory (export "memory") 1)
      (func (export "grow") (param i32) (result i32)
        local.get 0
        memory.grow))
    "#;
    let wasm = wat::parse_str(wat).unwrap();
    let mut plugin = Plugin::load(
        manifest("", r#""memory_bytes":131072"#),
        &wasm,
        &CapabilitySet::none(),
    )
    .unwrap();
    // One more page fits the 128 KiB cap; a huge grow traps
    // instead of allocating.
    assert_eq!(
        plugin
            .call("grow", &[PluginValue::I32 { value: 1 }])
            .unwrap(),
        [PluginValue::I32 { value: 1 }]
    );
    // Denied growth reports -1 (or traps); either way the
    // allocation does not happen and the size is unchanged.
    let denied = plugin.call("grow", &[PluginValue::I32 { value: 100_000 }]);
    assert!(denied.is_err() || denied.unwrap() == [PluginValue::I32 { value: -1 }]);
    assert_eq!(
        plugin
            .call("grow", &[PluginValue::I32 { value: 0 }])
            .unwrap(),
        [PluginValue::I32 { value: 2 }]
    );
}

#[test]
fn deep_recursion_traps_instead_of_overflowing_the_host() {
    let wat = r#"
    (module
      (func $again (call $again))
      (func (export "recurse") call $again))
    "#;
    let mut plugin = load(wat, "", &CapabilitySet::none()).unwrap();
    assert!(plugin.call("recurse", &[]).is_err());
}

#[test]
fn malformed_and_oversized_modules_are_rejected() {
    let manifest = manifest("", "");
    for bytes in [
        &b""[..],
        b"not wasm at all",
        b"\0asm\x01\0\0\0garbage",
        // Text format does not load.
        b"(module)",
    ] {
        assert!(Plugin::load(manifest.clone(), bytes, &CapabilitySet::none()).is_err());
    }
    let oversized = vec![0u8; palim_plugin::MAX_MODULE_BYTES + 1];
    assert!(Plugin::load(manifest, &oversized, &CapabilitySet::none()).is_err());
}

#[test]
fn hostile_module_bytes_never_panic() {
    let manifest = manifest("", "");
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..2_000 {
        let mut bytes = b"\0asm\x01\0\0\0".to_vec();
        for _ in 0..64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            bytes.push(u8::try_from(state & 0xff).unwrap());
        }
        let _ = Plugin::load(
            manifest.clone(),
            &bytes,
            &CapabilitySet::granted([Capability::Log, Capability::Clock]),
        );
    }
}

#[test]
fn start_function_cannot_hang_loading() {
    let wat = r#"
    (module
      (func $spin (loop (br 0)))
      (start $spin))
    "#;
    let wasm = wat::parse_str(wat).unwrap();
    let result = Plugin::load(
        manifest("", r#""fuel_per_call":100000"#),
        &wasm,
        &CapabilitySet::none(),
    );
    assert!(matches!(result, Err(PluginError::FuelExhausted)));
}

#[test]
fn export_flood_is_refused_at_load() {
    let mut wat = String::from("(module");
    for index in 0..=palim_plugin::MAX_EXPORTS {
        wat.push_str(&format!(" (func (export \"f{index}\"))"));
    }
    wat.push(')');
    assert!(load(&wat, "", &CapabilitySet::none()).is_err());
}
