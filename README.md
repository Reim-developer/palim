# Palim

Palim is a text editor for Linux, macOS, and Windows. Edits
are appended to a checksummed journal and flushed before
they are applied in memory, so reopening a document after a
crash restores unsaved changes.

![Palim editing crates/palim-core/src/journal.rs](docs/screenshot.png)

## Features

- Piece-table buffer over a memory-mapped file, with a
  sparse line index, log filtering, and tail following for
  large files.
- Undo and redo, atomic save, multiple documents, split
  editor groups, a workspace file tree, workspace search,
  and a command palette.
- Insert and Normal modes with customizable key bindings.
- JSONC user and workspace settings with diagnostics.
- Tree-sitter outline and highlighting for Python,
  JavaScript, and TypeScript.
- Language-server support through Pyright and vtsls, which
  are installed separately.
- Encoding detection and conversion for UTF-8/16/32,
  Windows-1252/1258, Shift_JIS, GBK, Big5, and EUC-KR, plus
  LF/CRLF conversion.
- Image viewing with header, EXIF, and ICC information.
  The bundled image-editor plugin in `plugins/image-editor`
  adds grayscale, invert, brightness, and flip editing;
  install it from the Plugins panel, preview the result,
  and save it as a new PNG copy. The original file is
  never overwritten.
- A Git panel, a database panel for SQLite and PostgreSQL,
  WebAssembly plugins, a merge and agent transaction
  review panel, and an integrated terminal.

## Install

Download the build for your platform from the
[releases page](https://github.com/Reim-developer/palim/releases):

- macOS: open the `.dmg` and drag Palim to Applications.
- Windows: run the NSIS installer (`.exe`).
- Linux: install the `.deb` package, or make the
  `.AppImage` executable and run it.

Builds are not signed with a developer certificate, so
macOS Gatekeeper and Windows SmartScreen may warn on first
launch. Verify downloads against `SHA256SUMS.txt` on the
release page before installing.

## Build from source

You need Rust, Node.js, and pnpm. On Linux you also need
the Tauri system libraries, including
`libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`,
`librsvg2-dev`, `libssl-dev`, and `libxdo-dev`.

```sh
pnpm install
pnpm build
cargo run -p palim-desktop
```

## Development

```sh
cargo test --workspace
cargo test --doc
pnpm typecheck
pnpm test
```

The language-server tests run when Pyright and vtsls are
installed. Setting `PALIM_REQUIRE_LSP_SERVERS=1` makes a
missing server a test failure.

API documentation for the Rust crates is in their rustdoc
comments:

```sh
cargo doc --workspace --no-deps --open
```

Examples are in each crate's `examples/` directory and run
with `cargo run -p <crate> --example <name>`.

## License

Apache-2.0. Recipients must credit Palim via a link to its
repository in their NOTICE file, per section 4(d) of the
license; see [NOTICE](NOTICE).

Old ink, new ink, one page -
nothing written is erased,
the page remembers.
