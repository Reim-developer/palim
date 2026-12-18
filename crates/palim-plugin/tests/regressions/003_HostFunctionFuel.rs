//! Regression 003: host functions did not charge fuel, so
//! a guest loop made the host allocate, copy, and
//! UTF-8-validate a 4 KiB log message per iteration for a
//! few instructions of fuel -- a large time amplification,
//! worst with invalid UTF-8, which never fills the log
//! buffer and so is never dropped cheaply. Host calls now
//! charge the call's fuel budget before doing any work.

use palim_plugin::{Capability, CapabilitySet, Manifest, Plugin, PluginError, PluginValue};

fn load(wat: &str, fuel: u64) -> Plugin {
    let manifest = Manifest::parse(&format!(
        r#"{{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm",
            "capabilities":["log","clock"],"limits":{{"fuel_per_call":{fuel}}}}}"#
    ))
    .unwrap();
    let wasm = wat::parse_str(wat).unwrap();
    let granted = CapabilitySet::granted([Capability::Log, Capability::Clock]);
    Plugin::load(manifest, &wasm, &granted).unwrap()
}

const WAT: &str = r#"
(module
  (import "palim" "log" (func $log (param i32 i32) (result i32)))
  (import "palim" "clock_ms" (func $clock (result i64)))
  (memory (export "memory") 1)
  ;; 0xff at offset 0: every 4 KiB message from here is
  ;; invalid UTF-8 and never enters the log buffer.
  (data (i32.const 0) "\ff")
  (data (i32.const 8192) "hi")
  (func (export "flood_invalid") (param i32) (result i32)
    (local $i i32)
    (block $done
      (loop $again
        (br_if $done (i32.ge_s (local.get $i) (local.get 0)))
        (drop (call $log (i32.const 0) (i32.const 4096)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $again)))
    (local.get $i))
  (func (export "spin_clock") (param i32) (result i32)
    (local $i i32)
    (block $done
      (loop $again
        (br_if $done (i32.ge_s (local.get $i) (local.get 0)))
        (drop (call $clock))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $again)))
    (local.get $i))
  (func (export "greet") (result i32)
    (call $log (i32.const 8192) (i32.const 2))))
"#;

#[test]
fn log_flood_spends_fuel_not_host_time() {
    /* 1,000 invalid 4 KiB messages: a few ten-thousands of
     * guest instructions, but each message charges the
     * budget for the host copy and validation, so a
     * million fuel cannot cover the loop. */
    let mut plugin = load(WAT, 1_000_000);
    assert!(matches!(
        plugin.call("flood_invalid", &[PluginValue::I32 { value: 1_000 }]),
        Err(PluginError::FuelExhausted)
    ));
    /* Ordinary logging still works under a fresh budget. */
    assert_eq!(
        plugin.call("greet", &[]).unwrap(),
        [PluginValue::I32 { value: 0 }]
    );
    assert_eq!(plugin.take_log(), ["hi"]);
}

#[test]
fn clock_calls_charge_fuel_too() {
    let mut plugin = load(WAT, 500_000);
    assert!(matches!(
        plugin.call("spin_clock", &[PluginValue::I32 { value: 50_000 }]),
        Err(PluginError::FuelExhausted)
    ));
}
