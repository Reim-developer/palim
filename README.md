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
| Rendering | Virtualized line window; the webview never holds the whole document |

## Layout

- `crates/palim-core` - the engine: piece table, journal, document.
- `apps/desktop` - the Tauri desktop application.

## Usage

Build and test the engine:

```sh
cargo test -p palim-core
cargo run -p palim-core --example edit_and_recover
```

Run the desktop application:

```sh
cargo run -p palim-desktop
```

Enter a file path and choose Open. Editing keys follow the usual
conventions: Ctrl+S saves, Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y
redoes. Unsaved edits are journaled beside the file as
`<name>.palim-journal` and recovered on the next open.

The full engine API is specified in [docs/api.md](docs/api.md).

## License

Apache-2.0. Recipients must credit Palim via a link to its repository
in their NOTICE file, per section 4(d) of the license; see
[NOTICE](NOTICE).

Old ink, new ink, one page -
nothing written is erased,
the page remembers.
