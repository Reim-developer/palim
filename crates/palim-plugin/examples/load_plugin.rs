//! Example: load a plugin with no capabilities granted and
//! call it. The module is assembled from WAT here only so the
//! example is self-contained; distributed plugins ship binary
//! `.wasm`, which is all the host accepts.
//!
//! Run with: `cargo run -p palim-plugin --example load_plugin`

use palim_plugin::{CapabilitySet, Manifest, Plugin, PluginValue};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest =
        Manifest::parse(r#"{"name":"demo","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#)?;
    let wasm = wat::parse_str(
        "(module (func (export \"add\") (param i32 i32) (result i32)
           local.get 0 local.get 1 i32.add))",
    )?;
    let mut plugin = Plugin::load(manifest, &wasm, &CapabilitySet::none())?;
    let result = plugin.call(
        "add",
        &[
            PluginValue::I32 { value: 19 },
            PluginValue::I32 { value: 23 },
        ],
    )?;
    println!("add(19, 23) = {result:?}");

    // Text payloads use the bounded guest-memory convention:
    // the plugin exports memory, palim_alloc, and a function
    // taking (ptr, len) and returning a packed (ptr, len).
    let manifest =
        Manifest::parse(r#"{"name":"shout","version":"0.1.0","api":1,"entry":"plugin.wasm"}"#)?;
    let wasm = wat::parse_str(
        "(module (memory (export \"memory\") 1)
           (func (export \"palim_alloc\") (param i32) (result i32) i32.const 1024)
           (func (export \"echo\") (param i32 i32) (result i64)
             (i64.or (i64.shl (i64.extend_i32_u (local.get 0)) (i64.const 32))
                     (i64.extend_i32_u (local.get 1)))))",
    )?;
    let mut plugin = Plugin::load(manifest, &wasm, &CapabilitySet::none())?;
    println!("echo = {:?}", plugin.call_text("echo", "hello")?);
    Ok(())
}
