#!/bin/sh
# Builds the plugin module and copies it next to the
# manifest, where the Palim plugin host loads it from.
set -eu
cd "$(dirname "$0")"
cargo build --release --locked --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/palim_image_editor.wasm image-editor.wasm
