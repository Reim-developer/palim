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
  completion, hover, go-to-definition, rename, references,
  code actions, and signature help. Servers are not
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
- Git panel (Space g in Normal mode, or the rail): branch and
  upstream distance, staged and unstaged changes with a bounded
  diff per file, and explicit stage, unstage, and commit
  actions -- nothing is staged or committed implicitly. Branch
  create, switch, and delete, stash push, pop, and drop, and
  fetch and push are explicit actions naming their branch,
  entry, or remote; credentials are entered per action and
  never stored, pushes are never forced, and switching refuses
  to overwrite uncommitted changes. It runs on libgit2 in the
  Rust backend, which never executes repository code: hooks
  and external filter or diff drivers do not run, so commits
  skip hooks and Git LFS pointers are not created. SSH and
  local remotes work in every build; HTTPS remotes need a
  non-Windows build. The browser preview reports Git as
  unavailable.
- Database panel (the rail): open a SQLite database or
  connect to PostgreSQL and browse tables and views one page
  at a time, or run one read-only statement. Read-only is the
  default; a writable session is opened or connected
  explicitly, writes run through a separate execute action
  that accepts write statements only, with explicit begin,
  commit, and rollback, and opening a
  writable SQLite file never creates one. `ATTACH`, extension
  loading, and write pragmas are rejected, parameters are
  bound, cell previews are truncated with their true lengths
  shown, and a statement that runs past its time budget is
  interrupted. PostgreSQL requires verified TLS unless the
  connection explicitly disables it, and passwords are never
  stored. The browser preview reports the panel as
  unavailable.
- WebAssembly plugins (the Plugins panel): a plugin is a
  binary `.wasm` module plus a JSON manifest naming the
  capabilities it requests. Inspecting a folder shows the
  request before anything loads; grants default to none and
  are chosen explicitly at install time. Plugins run in an
  interpreter sandbox with bounded memory, stack, and
  per-call execution budget, and receive nothing ambiently --
  no filesystem, network, environment, or WASI; the only
  host functions are the capabilities the manifest requests
  and the user explicitly grants (`log`, `clock`). Installed
  plugins can be enabled, disabled, and uninstalled, and
  exports take scalar arguments or bounded UTF-8 text passed
  through guest memory. Installations and grants live only
  for the session.
- Review panel (the rail): structural three-way merge and
  verified agent transactions over the open document. A merge
  names its base and theirs files, shows each conflict as a
  bounded preview of base, ours, and theirs (the exact text
  stays server-side), and applies only the
  resolutions chosen per conflict -- and only while the
  document still holds the text the merge started from. An
  agent proposal is previewed with its validation outcome,
  approved or discarded explicitly, applied as one undo step
  after revalidation, and rolled back through its verified
  inverse, which refuses to run over later edits. The same
  machinery is the `palim-core` library API; see the
  `merge_and_agent` example.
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

The live language-server tests run when Pyright and vtsls
are installed and skip with a message when they are not.
CI installs both and sets `PALIM_REQUIRE_LSP_SERVERS=1`,
which turns a missing server into a test failure instead
of a skip.

The engine API is specified in [docs/api.md](docs/api.md).

## License

Apache-2.0. Recipients must credit Palim via a link to its
repository in their NOTICE file, per section 4(d) of the
license; see [NOTICE](NOTICE).

Old ink, new ink, one page -
nothing written is erased,
the page remembers.
