//! The bounded byte/text convention against real modules:
//! a working transform, and hostile returns that must be
//! refused without a host read past guest memory.

use palim_plugin::{CapabilitySet, Manifest, Plugin, MAX_PLUGIN_BYTES};

fn load(wat: &str) -> Plugin {
    let manifest =
        Manifest::parse(r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#)
            .unwrap();
    let wasm = wat::parse_str(wat).unwrap();
    Plugin::load(manifest, &wasm, &CapabilitySet::none()).unwrap()
}

/// Bump allocator at 1024, ASCII uppercase in place, packed
/// return of the same buffer. `palim_free` counts its calls
/// in memory so the test can see the host free exactly once
/// for an in-place result.
const UPPER: &str = r#"
(module
  (memory (export "memory") 1)
  (global $next (mut i32) (i32.const 1024))
  (func (export "palim_alloc") (param i32) (result i32)
    (local $ptr i32)
    global.get $next
    local.set $ptr
    global.get $next
    local.get 0
    i32.add
    global.set $next
    local.get $ptr)
  (func (export "palim_free") (param i32 i32)
    i32.const 0
    i32.const 0
    i32.load
    i32.const 1
    i32.add
    i32.store)
  (func (export "free_count") (result i32)
    i32.const 0
    i32.load)
  (func (export "upper") (param i32 i32) (result i64)
    (local $i i32)
    (block $done
      (loop $each
        local.get $i
        local.get 1
        i32.ge_u
        br_if $done
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        ;; Rewrite the byte just passed when it is lowercase.
        (local.set $i (i32.sub (local.get $i) (i32.const 1)))
        (if (i32.and
              (i32.ge_u (i32.load8_u (i32.add (local.get 0) (local.get $i))) (i32.const 97))
              (i32.le_u (i32.load8_u (i32.add (local.get 0) (local.get $i))) (i32.const 122)))
          (then
            (i32.store8
              (i32.add (local.get 0) (local.get $i))
              (i32.sub
                (i32.load8_u (i32.add (local.get 0) (local.get $i)))
                (i32.const 32)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        br $each))
    (i64.or
      (i64.shl (i64.extend_i32_u (local.get 0)) (i64.const 32))
      (i64.extend_i32_u (local.get 1))))
  (func (export "echo_bytes") (param i32 i32) (result i64)
    (i64.or
      (i64.shl (i64.extend_i32_u (local.get 0)) (i64.const 32))
      (i64.extend_i32_u (local.get 1)))))
"#;

#[test]
fn text_transform_round_trips_through_guest_memory() {
    let mut plugin = load(UPPER);
    assert!(plugin.is_text_function("upper"));
    assert!(!plugin.is_text_function("free_count"));
    assert_eq!(
        plugin.call_text("upper", "hello, Palim!").unwrap(),
        "HELLO, PALIM!"
    );
    assert_eq!(plugin.call_text("upper", "").unwrap(), "");
    assert_eq!(
        plugin.call_bytes("echo_bytes", &[0, 159, 255]).unwrap(),
        [0, 159, 255]
    );
    /* In-place results are freed once, not twice, and the
     * empty call allocates and frees nothing: two frees. */
    let count = plugin.call("free_count", &[]).unwrap();
    assert_eq!(count, [palim_plugin::PluginValue::I32 { value: 2 }]);
}

#[test]
fn oversized_input_is_refused_before_the_plugin_runs() {
    let mut plugin = load(UPPER);
    let input = vec![b'a'; MAX_PLUGIN_BYTES + 1];
    assert!(plugin.call_bytes("echo_bytes", &input).is_err());
}

#[test]
fn hostile_returns_are_refused() {
    for wat in [
        /* Returned range far past memory. */
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
             (func (export "bad") (param i32 i32) (result i64)
               i64.const 4294963001032714))"#,
        /* Returned length past the cap, in bounds or not. */
        r#"(module (memory (export "memory") 17)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
             (func (export "bad") (param i32 i32) (result i64)
               (i64.or (i64.shl (i64.const 1024) (i64.const 32))
                       (i64.const 1048577))))"#,
        /* Negative packed value. */
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
             (func (export "bad") (param i32 i32) (result i64) i64.const -1))"#,
        /* Allocator hands back an out-of-bounds buffer. */
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 999999)
             (func (export "bad") (param i32 i32) (result i64) i64.const 0))"#,
        /* Allocator refuses. */
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const -1)
             (func (export "bad") (param i32 i32) (result i64) i64.const 0))"#,
    ] {
        let mut plugin = load(wat);
        assert!(plugin.call_text("bad", "hello").is_err(), "{wat}");
    }
}

#[test]
fn missing_or_mistyped_convention_exports_are_refused() {
    for wat in [
        /* No allocator. */
        r#"(module (memory (export "memory") 1)
             (func (export "bad") (param i32 i32) (result i64) i64.const 0))"#,
        /* No memory. */
        r#"(module
             (func (export "palim_alloc") (param i32) (result i32) i32.const 0)
             (func (export "bad") (param i32 i32) (result i64) i64.const 0))"#,
        /* Scalar function called through the text convention. */
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
             (func (export "bad") (param i32) (result i32) local.get 0))"#,
        /* Mistyped palim_free is a plugin bug, not an absence. */
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
             (func (export "palim_free") (param i32))
             (func (export "bad") (param i32 i32) (result i64) i64.const 0))"#,
    ] {
        let mut plugin = load(wat);
        assert!(!plugin.is_text_function("bad"), "{wat}");
        assert!(plugin.call_text("bad", "hello").is_err(), "{wat}");
    }
}

#[test]
fn non_utf8_output_is_an_error_not_a_lossy_conversion() {
    let wat = r#"
    (module
      (memory (export "memory") 1)
      (data (i32.const 2048) "\ff\fe")
      (func (export "palim_alloc") (param i32) (result i32) i32.const 1024)
      (func (export "bad") (param i32 i32) (result i64)
        (i64.or (i64.shl (i64.const 2048) (i64.const 32)) (i64.const 2))))
    "#;
    let mut plugin = load(wat);
    assert!(plugin.call_text("bad", "hello").is_err());
    assert_eq!(plugin.call_bytes("bad", b"hello").unwrap(), [0xff, 0xfe]);
}

#[test]
fn empty_text_needs_no_allocation() {
    /* The allocator refuses zero-length requests with -1,
     * as real allocators do; empty input and empty output
     * still round-trip. */
    let mut plugin = load(
        r#"(module (memory (export "memory") 1)
             (func (export "palim_alloc") (param i32) (result i32)
               (if (result i32) (i32.eqz (local.get 0))
                 (then (i32.const -1))
                 (else (i32.const 1024))))
             (func (export "echo") (param i32 i32) (result i64)
               (i64.or (i64.shl (i64.extend_i32_u (local.get 0)) (i64.const 32))
                       (i64.extend_i32_u (local.get 1)))))"#,
    );
    assert_eq!(plugin.call_text("echo", "").unwrap(), "");
    assert_eq!(plugin.call_text("echo", "hi").unwrap(), "hi");
}
