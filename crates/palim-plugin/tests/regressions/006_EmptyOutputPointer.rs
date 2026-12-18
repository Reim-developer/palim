//! Regression 006: the text ABI documents empty output as
//! `out_len = 0` with any pointer, including the
//! allocator's -1 refusal spelling, but the packed range
//! was range-checked as a signed integer first, so
//! `(ptr = -1, len = 0)` -- a negative packed i64 -- was
//! rejected as out of bounds. The halves are unsigned and
//! are now bit-cast. Empty output also freed the (0, 0)
//! placeholder range; it owns no buffer and frees nothing.

use palim_plugin::{CapabilitySet, Manifest, Plugin, PluginValue};

fn load(returned: i64) -> Plugin {
    let wat = format!(
        r#"(module
             (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
             (func (export "palim_free") (param i32 i32)
               i32.const 0
               i32.const 0
               i32.load
               i32.const 1
               i32.add
               i32.store)
             (func (export "free_count") (result i32) i32.const 0 i32.load)
             (func (export "empty") (param i32 i32) (result i64)
               i64.const {returned}))"#
    );
    let manifest =
        Manifest::parse(r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#)
            .unwrap();
    let wasm = wat::parse_str(&wat).unwrap();
    Plugin::load(manifest, &wasm, &CapabilitySet::none()).unwrap()
}

#[test]
fn empty_output_accepts_any_pointer_and_frees_only_the_input() {
    /* (ptr = -1, len = 0) and (ptr = 999999, len = 0). */
    for returned in [-4_294_967_296_i64, 999_999_i64 << 32] {
        let mut plugin = load(returned);
        assert_eq!(plugin.call_text("empty", "hello").unwrap(), "");
        /* Only the input buffer is freed, exactly once. */
        assert_eq!(
            plugin.call("free_count", &[]).unwrap(),
            [PluginValue::I32 { value: 1 }],
            "returned {returned}"
        );
    }
}
