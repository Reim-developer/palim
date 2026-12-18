//! Regression 001: the host log buffer was bounded only by
//! total bytes, so a plugin logging empty messages in a loop
//! never tripped the cap and grew the message vector without
//! limit. The buffer is now bounded by message count too;
//! excess messages are dropped and counted, exactly like
//! byte-oversized ones.

use palim_plugin::{Capability, CapabilitySet, Manifest, Plugin, PluginValue, MAX_LOG_MESSAGES};

#[test]
fn empty_log_flood_is_capped_by_message_count() {
    let wat = r#"
    (module
      (import "palim" "log" (func $log (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "hi")
      ;; Logs an empty message `count` times; returns how many
      ;; the host accepted.
      (func (export "flood_empty") (param i32) (result i32)
        (local $i i32)
        (local $accepted i32)
        (block $done
          (loop $again
            (br_if $done (i32.ge_s (local.get $i) (local.get 0)))
            (if (i32.eqz (call $log (i32.const 0) (i32.const 0)))
              (then
                (local.set $accepted
                  (i32.add (local.get $accepted) (i32.const 1)))))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $again)))
        (local.get $accepted))
      (func (export "greet") (result i32)
        (call $log (i32.const 0) (i32.const 2))))
    "#;
    let manifest = Manifest::parse(
        r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm",
            "capabilities":["log"],"limits":{}}"#,
    )
    .unwrap();
    let wasm = wat::parse_str(wat).unwrap();
    let granted = CapabilitySet::granted([Capability::Log]);
    let mut plugin = Plugin::load(manifest, &wasm, &granted).unwrap();

    let attempts = i32::try_from(MAX_LOG_MESSAGES).unwrap() + 500;
    let accepted = plugin
        .call("flood_empty", &[PluginValue::I32 { value: attempts }])
        .unwrap();
    assert_eq!(
        accepted,
        [PluginValue::I32 {
            value: i32::try_from(MAX_LOG_MESSAGES).unwrap()
        }],
        "only the count cap worth of empty messages is kept"
    );
    assert_eq!(plugin.dropped_log_messages(), 500);
    let log = plugin.take_log();
    assert_eq!(log.len(), MAX_LOG_MESSAGES);
    assert!(log.iter().all(String::is_empty));

    /* Draining resets the count budget: logging works again. */
    assert_eq!(
        plugin.call("greet", &[]).unwrap(),
        [PluginValue::I32 { value: 0 }]
    );
    assert_eq!(plugin.take_log(), ["hi"]);
}
