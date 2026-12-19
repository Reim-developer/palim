# Builds the plugin module and copies it next to the
# manifest, where the Palim plugin host loads it from.
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
cargo build --release --locked --target wasm32-unknown-unknown
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item target/wasm32-unknown-unknown/release/palim_image_editor.wasm image-editor.wasm -Force
