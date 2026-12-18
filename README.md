# Palim

A text editor built on one requirement: text is never lost.

Every edit is written to a checksummed journal and flushed to
storage before it is applied in memory. If the process dies
before saving, reopening the document restores the exact
unsaved state.

## Features

- Piece-table buffer over a memory-mapped file; edit cost does
  not grow with document size, and huge logs open in place
  with a sparse line index, filtering, and tail following.
- Transactional undo and redo, journaled like any other edit.
- Atomic save; the journal checkpoints only after the file is
  replaced.
- Multiple documents, a workspace file tree, command palette,
  Insert and Normal modes, and customizable key bindings.
- Split editor: editor groups in a nested row/column layout
  with draggable sashes, per-group tabs and view state, tab
  drag between groups and to group edges, Open to Side, and
  group focus commands. A document shown in several groups
  stays in sync and closes only with its last tab.
- JSONC settings in user (`~/.palim/settings.json`) and
  workspace (`.palim/settings.json`) scopes, with typo
  diagnostics and suggestions.
- Tree-sitter outline and syntax highlighting for Python,
  JavaScript, and TypeScript.
- Language servers through the Rust backend: Pyright for
  Python, vtsls for JavaScript and TypeScript. Diagnostics,
  completion, hover, and go-to-definition. Servers are not
  bundled; install them once with `npm install -g pyright`
  and `npm install -g @vtsls/language-server`, or let Palim
  find them in the project's `node_modules/.bin`.
- Raster images (PNG, JPEG, GIF, WebP, AVIF, BMP, ICO) open
  as read-only views with fit and actual-size zoom, plus a
  deep header panel: format from magic bytes, dimensions, bit
  depth, color model, ICC profile, EXIF, embedded text, and
  the chunk or segment structure. SVG stays editable text.
- A full Files explorer: right-click menus, multi-select,
  inline create and rename, cut/copy/paste, drag and drop
  (Alt copies), operating-system file drops, delete to the
  system trash, reveal in the file manager, and tab drag
  reorder. Renames and moves carry unsaved edits and their
  journals along.
- Search in folder (Ctrl+Shift+F): literal search across the
  workspace in the Rust backend, respecting ignore files,
  with match-case and whole-word toggles, results grouped by
  file, and a scope selector for subfolders (also Find in
  Folder from the tree). Unsaved edits are searched from
  memory.
- Integrated terminal (Ctrl+`): real shell sessions in a
  resizable bottom panel with tabs, in the workspace folder
  when one is open. The shell is explicit and user-scoped:
  `terminal.shell` and `terminal.args` in user settings run
  exactly as written, with no implicit flags, and a workspace
  value is ignored with a diagnostic; the `toggleTerminal`
  and `newTerminal` key bindings are user-scoped the same
  way, so a workspace cannot put session creation on a key.
  Empty selects the user's shell on Unix and PowerShell on
  Windows. Input and output are flow-controlled with bounded
  queues and acknowledgements. Closing a tab terminates the
  shell's session on Linux, verified by leader start time,
  and its job object on Windows (a session that cannot join
  a job object does not start; a grandchild spawned before
  the shell joins the job, or by a shell that exits
  instantly, can escape it); on other Unix platforms it
  terminates the shell's process group while the shell
  runs, and a program that starts its own session with
  `setsid` escapes cleanup on Unix. Quitting within the
  termination grace period finishes pending terminations.
  Scrollback is bounded by `terminal.scrollback` (default
  5000 lines, 100000 across all sessions). Ctrl+Shift+C
  copies the selection and Ctrl+Shift+V pastes; Ctrl+C stays
  with the shell. Only http, https, and mailto links open.
- Encoding detection and conversion: UTF-8/16/32,
  Windows-1252/1258, Shift_JIS, GBK, Big5, EUC-KR, plus
  LF/CRLF conversion.

## Getting started

```sh
pnpm install
pnpm build
cargo run -p palim-desktop
```

Check the engine and the frontend:

```sh
cargo test -p palim-core
pnpm typecheck
pnpm test
```

The engine API is specified in [docs/api.md](docs/api.md).

## License

Apache-2.0. Recipients must credit Palim via a link to its
repository in their NOTICE file, per section 4(d) of the
license; see [NOTICE](NOTICE).

Old ink, new ink, one page -
nothing written is erased,
the page remembers.
