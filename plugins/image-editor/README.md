# Image editor plugin for Palim

A WebAssembly plugin that transforms image pixels for the
Palim image viewer: grayscale, invert, brightness, flip
horizontal, and flip vertical. The desktop host decodes the
image file, sends raw RGBA pixels to this plugin in
horizontal bands, shows the result as a preview, and writes
it only when the user explicitly saves a copy. The original
file is never overwritten.

The plugin requests no capabilities. It receives pixels and
returns pixels; it has no filesystem, network, or clock
access.

## Install

In Palim, open the Plugins panel, choose this directory,
and install. No capability grants are requested. Then open
an image: the edit controls appear in the image bar when an
enabled plugin exports `transform_image`.

`image-editor.wasm` in this directory is the built module,
so installing needs no toolchain.

## Build

Rebuilding needs the `wasm32-unknown-unknown` Rust target:

```sh
rustup target add wasm32-unknown-unknown
./build.sh        # or .\build.ps1 on Windows
```

The script builds the release module and copies it to
`image-editor.wasm` next to `manifest.json`. Host-side unit
tests for the transform logic run with `cargo test` in this
directory.

## Protocol

One `transform_image` call transforms one band of RGBA
pixels through the plugin byte convention (`palim_alloc`,
`palim_free`, packed output range). The wire format is
documented in `src/lib.rs`: a 20-byte header (magic,
version, operation, parameter, width, rows) followed by
row-major RGBA bytes. Bands keep each call inside the host
byte cap; flip vertical reverses rows within a band and the
host places the band at the mirrored position. Alpha is
preserved by every operation. A rejected input returns an
error header with a code, never a partial transform.

## Limits

- The host decodes PNG, JPEG, GIF, BMP, and WebP input for
  editing and always saves the edited copy as PNG. An
  animated GIF contributes its first frame.
- One row must fit the host byte cap, so images wider than
  about 262,000 pixels cannot be edited. Height is banded
  and has no protocol limit; the host caps total pixels
  before decoding.

## License

Apache-2.0; see [LICENSE](LICENSE) and [NOTICE](NOTICE).
