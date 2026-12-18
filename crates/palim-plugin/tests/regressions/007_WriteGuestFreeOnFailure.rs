//! Regression 007: when the guest allocator returned a
//! range the host could not write the input into, the call
//! returned without freeing the allocation, leaking one
//! guest buffer per failed call. The host now releases the
//! range through `palim_free` before reporting the write
//! error.

use palim_plugin::{CapabilitySet, Manifest, Plugin, PluginValue};

#[test]
fn unwritable_input_buffer_is_freed_before_the_error() {
    let wat = r#"
    (module
      (memory (export "memory") 1)
      ;; Allocator hands back a range past the memory.
      (func (export "palim_alloc") (param i32) (result i32) i32.const 999999)
      ;; Free counts its calls at offset 0 and records the
      ;; last freed pointer at offset 4.
      (func (export "palim_free") (param i32 i32)
        i32.const 0
        i32.const 0
        i32.load
        i32.const 1
        i32.add
        i32.store
        i32.const 4
        local.get 0
        i32.store)
      (func (export "free_count") (result i32) i32.const 0 i32.load)
      (func (export "freed_ptr") (result i32) i32.const 4 i32.load)
      (func (export "echo") (param i32 i32) (result i64) i64.const 0))
    "#;
    let manifest =
        Manifest::parse(r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#)
            .unwrap();
    let wasm = wat::parse_str(wat).unwrap();
    let mut plugin = Plugin::load(manifest, &wasm, &CapabilitySet::none()).unwrap();

    assert!(plugin.call_text("echo", "hello").is_err());
    assert_eq!(
        plugin.call("free_count", &[]).unwrap(),
        [PluginValue::I32 { value: 1 }]
    );
    assert_eq!(
        plugin.call("freed_ptr", &[]).unwrap(),
        [PluginValue::I32 { value: 999_999 }]
    );
}
