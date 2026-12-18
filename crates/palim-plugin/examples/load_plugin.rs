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
    Ok(())
}
