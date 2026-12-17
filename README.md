# Palim

Palim is a text editor built on one requirement: text is never lost.

Every edit is appended to a checksummed write-ahead journal and flushed
to storage before it is applied in memory. If the process dies before
saving, reopening the document replays the journal and restores the
exact unsaved state. Saving replaces the file atomically and only then
checkpoints the journal.

## Design

| Component | Mechanism |
| --- | --- |
| Buffer | Piece table over a memory-mapped original and an append-only add buffer; edit cost is independent of document size |
| Undo | Transactional; a group of edits is one undo step, and undo/redo are themselves journaled |
| Journal | Append-only records, one per transaction, CRC-32 checked, `sync_data` before acknowledgement; a torn tail is ignored on recovery |
| Save | Temporary file in the same directory, flush, atomic rename, directory flush, journal checkpoint |
| Documents | Multiple open documents with independent journals and undo histories, addressed by id; untitled documents start journaling at their first save-as; closing a dirty tab asks Save / Don't Save / Cancel |
| Rendering | Virtualized line window; the webview never holds the whole document |
| Huge logs | Sparse line index (a checkpoint every 64 KiB, updated incrementally by edits), in-place `memmem` search, a line filter whose index stays in Rust (Ctrl+Shift+L), and tail following that reads only appended bytes (View menu, or Space T in Normal mode) |
| Settings | JSONC documents (comments, trailing commas): user `~/.palim/settings.json`, workspace `<workspace>/.palim/settings.json` overriding user; schema diagnostics underline typos with suggestions |
| Language servers | Pyright (Python) and vtsls (JavaScript/TypeScript) run as subprocesses of the Rust backend over stdio; the webview never does networking. Diagnostics underline in place, completion opens with Ctrl+Space or after a dot, hover with Ctrl+Shift+H or mouse dwell, definition with F12 or Ctrl+click. Servers are discovered via `PALIM_PYRIGHT_LANGSERVER` / `PALIM_VTSLS`, project `node_modules/.bin`, then `PATH`, and are never downloaded silently: a missing server reports its install command in the status bar (`npm install -g pyright`, `npm install -g @vtsls/language-server`) |
| Encoding | Detected on open (byte order mark, valid UTF-8, or a stated heuristic); UTF-8/16/32, Windows-1252/1258, Shift_JIS, GBK, Big5, EUC-KR. Non-UTF-8 files transcode to UTF-8 in memory and encode back on save; unmappable characters fail the save instead of being substituted |

## Layout

- `crates/palim-core` - the engine: piece table, journal, document.
- `packages/editor-core` - the frontend document interface: Tauri
  backend, in-memory preview backend, syntax tinting.
- `packages/keybindings` - key binding definitions, chord parsing,
  conflict detection.
- `packages/settings` - JSONC settings parsing, schema validation
  with typo suggestions, scope merging, comment-preserving
  rewrites, and the shipped `settings.schema.json`.
- `apps/desktop` - the Tauri desktop application. The interface is
  Svelte 5 with runes: state lives in `src/state` rune stores,
  components in `src/components` render chrome only, and the
  virtualized line surface updates imperatively. Imports use the
  `@/` alias and `@palim/*` package names.

## Usage

Build and test the engine:

```sh
cargo test -p palim-core
cargo run -p palim-core --example edit_and_recover
cargo run --release -p palim-core --example huge_log -- 256
```

Run the desktop application:

```sh
pnpm install
pnpm build
cargo run -p palim-desktop
```

Check the frontend:

```sh
pnpm typecheck
pnpm test
```

The File menu opens files (Ctrl+O) and directories
(Ctrl+Shift+O); an opened directory becomes the workspace, its
tree fills the Files panel, and its `.palim/settings.json` is the
workspace settings scope. Edit and View menus carry the remaining
commands with their current bindings; Ctrl+K opens the command
palette. Editing keys follow the usual conventions: Ctrl+S
saves, Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y redoes.

Settings are JSONC documents (JSON with comments and trailing
commas), in two scopes:

| Scope | Path | Precedence |
| --- | --- | --- |
| User | `~/.palim/settings.json` (`PALIM_HOME` replaces `~/.palim`) | Overrides defaults |
| Workspace | `<workspace>/.palim/settings.json` | Overrides user |

The workspace root is the directory opened through the File
menu. Before one is opened, it is the nearest ancestor of the
open document that already has a `.palim/settings.json`; when
none exists, the document's directory is proposed and the file
is created only when workspace settings are first written or
opened. Both scopes
share one shape:

```jsonc
{
    // Comments and trailing commas are allowed.
    "editor": {
        "tabSize": 4,
        "insertSpaces": true,
    },
    "keyBindings": [
        { "command": "palette", "keys": "ctrl+k" },
        { "command": "panelFiles", "keys": "space e", "scope": "normal" },
    ],
}
```

`keyBindings` entries override per command; unlisted commands
keep their default keys, and a later entry for the same command
wins. `scope` is `global` (every mode) or `normal` (Normal mode
only) and defaults to the command's built-in scope. Unknown
fields, commands, scopes, and malformed keys are underlined in
the editor with a suggestion where one is plausible; valid
entries apply even beside a typo, and a syntax error keeps the
last valid settings effective. The schema ships as
`packages/settings/settings.schema.json`.

Settings (Ctrl+,) edits the same documents: choose User or
Workspace, select a binding, and press the new keys; the change
applies immediately, rewrites that scope's `settings.json`
without dropping comments, and rows whose effective value comes
from the other scope say so. Open JSON edits the document as
text. Unsaved settings edits are journaled like any document
and recovered on the next load. Conflicting bindings are marked.

Unsaved edits are journaled beside the file as
`<name>.palim-journal` and recovered on the next open. The status bar
shows the detected encoding and line ending next to the cursor
position; clicking either reopens the file under another encoding,
converts the encoding on save, or converts line endings. Replace
all runs as one journaled transaction, so one undo restores the
whole document.

The full engine API is specified in [docs/api.md](docs/api.md).

## License

Apache-2.0. Recipients must credit Palim via a link to its repository
in their NOTICE file, per section 4(d) of the license; see
[NOTICE](NOTICE).

Old ink, new ink, one page -
nothing written is erased,
the page remembers.
