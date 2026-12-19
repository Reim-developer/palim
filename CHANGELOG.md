# Changelog

## 0.1.0

- Image editing through the bundled image-editor plugin
  (`plugins/image-editor`): the desktop core decodes PNG,
  JPEG, GIF, BMP, WebP, and ICO images, the sandboxed
  plugin transforms RGBA bands (grayscale, invert,
  brightness, flip horizontal and vertical), and the
  result previews in the image viewer. Saving writes a
  new PNG copy the user names; existing files and the
  original are never overwritten. The plugin requests no
  capabilities.
- Piece-table engine over a memory-mapped original buffer.
- Transactional undo and redo.
- Durable write-ahead journal with crash recovery and torn-tail
  detection.
- Atomic save with journal checkpointing.
- Tauri desktop application with a virtualized line window,
  Svelte interface, command palette, and Insert/Normal modes.
- Encoding detection and conversion (UTF-8/16/32, Windows-1252/1258,
  Shift_JIS, GBK, Big5, EUC-KR) and LF/CRLF conversion on save.
- Find and replace all as one journaled transaction.
- Customizable key bindings, persisted in settings.
- JSONC settings in user (`~/.palim/settings.json`) and workspace
  (`.palim/settings.json`) scopes, with schema diagnostics and a
  synchronized Settings panel.
- Multiple documents: real tabs over per-document Rust state,
  untitled documents, native open and save-as dialogs, and a
  Save / Don't Save / Cancel prompt when closing a dirty tab.
- Menu bar (File, Edit, View) and workspace directories: Open
  Directory lists a real file tree with lazy expansion, binds
  workspace settings to that directory, and replaces the
  open-by-path field. Clipboard and select-all are customizable
  bindings.
- Honest state reporting: Layers shows real undo and redo depths,
  settings paths are the resolved ones, the web preview starts
  empty and decodes picked files with their real encoding and line
  ending, and no panel presents stale or invented information.
- In-editor find bar (Ctrl+F) with live matches, next/previous,
  replace, and a right-click text menu with search-selection;
  the Find side panel is removed.
- Outline from tree-sitter WASM grammars and upstream tags
  queries for Python, JavaScript, and TypeScript/TSX, replacing
  the Markdown/Rust regex scan. Other file types report that no
  grammar ships yet; LSP document symbols come later.
- Syntax highlighting from upstream tree-sitter highlights
  queries for Python, JavaScript, and TypeScript/TSX, replacing
  regex tinting for those languages. Grammars are shared with
  the outline and load lazily as WASM assets.
- Huge-log support: sparse line index with incremental updates
  (index memory proportional to bytes, not lines), in-place
  memmem search without copying the document, a read-only line
  filter with original line numbers (Ctrl+Shift+L), and tail
  following that folds in only appended bytes. Word motion
  fetches a window around the cursor instead of the document.
- Bounded resident memory on huge files: full-document scans
  release mapped pages chunk by chunk, the filter index holds
  four bytes per matching line, and journal validation
  simulates on a shared-buffer clone instead of copying the
  document. The preview backend records inverse edits for
  undo instead of line-array snapshots.
- Language servers: Pyright for Python and vtsls for
  JavaScript/TypeScript, spawned by the Rust backend over
  stdio JSON-RPC. Diagnostics, completion (Ctrl+Space or after
  a dot), hover (Ctrl+Shift+H or mouse dwell), and go to
  definition (F12 or Ctrl+click), rename (F2), references
  (Shift+F12), code actions (Ctrl+.), and signature help
  (Ctrl+Shift+Space, or typing a call). Rename and code
  actions apply across files as one journaled transaction
  per open file; files that are not open are saved to disk.
  Server edits are contained to the workspace folder and
  open documents, stale versioned edits are refused, and a
  code action with both an edit and a command runs both.
  Servers are discovered from
  environment overrides, project `node_modules/.bin`, or
  `PATH`; a missing server is reported with its install
  command, never downloaded silently.
- Lazy line window bounded to 25-50 lines: the webview fetches
  and renders only that window however tall it is, outline
  fetches its head in window-sized batches, and find no longer
  fetches preview lines it does not display.
- The WebKit network process is evicted after page load on
  Linux: the frontend makes no network or storage loads (CSP
  limits it to its own custom protocol; networking belongs to
  the Rust backend), so the process is resident memory with no
  user. `PALIM_KEEP_NETWORK_PROCESS=1` opts out.
- JetBrains Mono is bundled with the application (Fontsource,
  OFL-1.1), so the editor surface no longer depends on a
  locally installed font.
- Errors are light corner notifications in the VS Code manner
  instead of truncated sticky status-bar text; confirmation
  dialogs are in-app and lose the heavy backdrop and shadow.
- A newly created file shows in Files immediately: untitled
  documents are listed there, and save-as into the workspace
  refreshes and expands the ancestor chain so the file is
  visible in the tree.
- Raster images (PNG, JPEG, GIF, WebP, AVIF, BMP, ICO) open as
  read-only image documents with fit and actual-size zoom,
  decoded by the webview from bytes the Rust backend reads;
  the empty Files panel states "No folder opened" instead of
  repeating the Open Directory command as a button.
- Image information panel: header inspection parsed from the
  file bytes (magic-byte format, dimensions, bit depth, color
  model, ICC profile, EXIF, embedded text and XMP, and the
  chunk/segment/box structure) beside the image view.
- Files explorer operations in the VS Code manner: right-click
  menus on files, folders, the workspace root, and empty space
  (New File/Folder, Open, Cut/Copy/Paste, Copy Path and Copy
  Relative Path, Rename, Delete, Reveal in File Manager,
  Refresh, Collapse All), multi-select with Ctrl/Cmd and Shift,
  keyboard navigation with F2/Delete/Ctrl+C/X/V, inline
  create and rename, drag and drop to move (Alt/Option copies),
  drag a file onto the editor to open it, drop files or folders
  from the operating system to open them or copy them into a
  tree folder, and tab drag reorder with a tab context menu
  (Close, Close Others, Close Saved, Copy Path, Reveal).
  Rename and move carry open documents, unsaved edits, and
  their journals to the new path; delete moves entries to the
  system trash on the desktop and asks first when unsaved
  edits would be lost.
- Generic capabilities use established libraries instead of
  local reimplementations: JSONC parsing and comment-preserving
  settings edits use Microsoft's jsonc-parser (the parser VS
  Code uses), typo suggestions use fastest-levenshtein, legacy
  encoding uses @kayahr/text-encoding and windows-1258, CRC-32
  uses crc-32 and crc32fast, command-palette ranking uses fzf,
  the Tauri bridge and native drag-and-drop use the official
  @tauri-apps/api, and the desktop shell uses base64, url,
  fs-err, fs_extra, trash, and tauri-plugin-opener.
- Files tree presentation in the VS Code manner: full-bleed
  22 px rows, indent guides, chevrons, an uppercase workspace
  root and Open editors section, file icons colored by
  language, symlink marks, hover-revealed panel actions, and
  a one-line "No folder opened" empty state.
- Search in folder: Ctrl+Shift+F (Space S in Normal mode)
  searches the workspace literally from the Rust backend,
  walking with the ignore crate so gitignore, ignore files,
  and global excludes apply, matching with memmem, and
  transcoding non-UTF-8 files before searching. Match-case
  and whole-word toggles, results grouped by file with
  highlighted previews and true totals past the 2,000-match
  cap, dirty documents searched from memory, and Find in
  Folder scoping from the tree context menu. The preview
  searches its virtual tree under the same contract, with
  gitignore semantics from the ignore package. Focus mode
  moves to Ctrl+Alt+F.
- Split editor: editor groups in a nested row/column layout
  with draggable sashes (double-click resets), per-group tabs
  and view state, Split Right (Ctrl+\) and Split Down
  (Ctrl+Alt+\), Open to Side, group focus commands
  (Ctrl+Alt+arrows, Ctrl+1/2/3), and Close Group. Tabs drag
  between groups and to a group edge to split; explorer files
  drag to a group center or edge. A document shown in several
  groups stays in sync and closes, with its dirty prompt, only
  when its last tab closes.
- Open-file, open-directory, and save-as pickers run outside
  the editor operation queue, in the caller's gesture, and a
  dismissed picker always resolves: opening a directory after
  one is already open always reaches the picker, and cancel
  never blocks later operations. In the preview, opening a
  second directory keeps the previous directory's files
  addressable for documents still open from it.
- Search scope selector in the Search panel lists the
  workspace subfolders, so a search scopes to a subfolder
  without the tree context menu. Subfolder roots are covered
  by tests in both backends.
- Preview directory picker: a selection whose `change` event
  arrives after focus returns is kept, and an empty folder
  opens under its real name where the browser reports it.
- Files tree: an empty folder shows its name once, with no
  note under it. A folder dropped on the editor becomes the
  workspace, empty or not, and a folder dropped on a tree
  folder is copied in with its empty subfolders. Where the
  browser cannot report the folder name, no name is shown
  and entries are created at the top level of the tree.
- Integrated terminal: real shell sessions over a
  pseudo-terminal in a resizable bottom panel with tabs
  (Ctrl+` toggles, Ctrl+Alt+` starts another session), also in
  the View menu, command palette, and rail. Sessions start in
  the workspace folder, keep scrollback and output while the
  panel is hidden, and show their exit state once with a
  restart action. `terminal.shell`, `terminal.args`, and the
  `toggleTerminal` and `newTerminal` key bindings are user
  settings only, validated with diagnostics; the shell runs
  exactly as configured and a workspace value is ignored.
  `terminal.scrollback` is bounded per session and in total.
  Input and output delivery are bounded with end-to-end
  acknowledgement flow control. Closing a tab or exiting the
  application terminates the shell's session on Linux
  (verified against the leader's start time, so a reused pid
  is never signalled, and nothing is signalled when identity
  cannot be verified) and its job object on Windows, where a
  session that cannot join a job object does not start and a
  grandchild spawned before the shell joins the job can
  escape it; on other Unix platforms it terminates the
  shell's process group while the shell runs, and a
  `setsid` daemon escapes cleanup on Unix. Quitting within
  the termination grace period finishes pending
  terminations, dropped or expired early output is
  acknowledged when its tab appears instead of stalling
  delivery, and a lone modifier does not cancel a pending
  key sequence. Signal exits name the signal, and only
  http, https, and mailto links open. Where no desktop
  backend exists, the panel states that the terminal is
  available in the desktop app and never simulates a shell.
- Git panel (Space g in Normal mode, or the rail): branch and
  upstream distance, staged and unstaged changes with a
  bounded diff per file, and explicit stage, unstage, and
  commit actions -- nothing is staged or committed
  implicitly. Branch create, switch, and delete, stash push,
  pop, and drop, and fetch and push name their branch, entry,
  or remote explicitly; credentials are per action and never
  stored, pushes are never forced, and switching refuses to
  overwrite uncommitted changes. It runs on libgit2 in the
  Rust backend, which never executes repository code: hooks
  and external filter or diff drivers do not run, so commits
  skip hooks and Git LFS pointers are not created. SSH and
  local remotes work in every build; HTTPS remotes need a
  non-Windows build. The browser preview reports Git as
  unavailable.
- Database panel (the rail): open a SQLite database or
  connect to PostgreSQL and browse tables and views one page
  at a time, or run one read-only statement with bound
  parameters. Read-only is the default; writable sessions are
  explicit, writes run through a separate execute action
  with explicit transactions, and opening a writable SQLite
  file never creates one. `ATTACH`, extension loading, and
  write pragmas are rejected, cell previews are truncated
  with their true lengths shown, and a statement that runs
  past its time budget is interrupted. PostgreSQL requires
  verified TLS unless explicitly disabled; passwords are
  never stored. The browser preview reports the panel as
  unavailable.
- WebAssembly plugins (the Plugins panel): a plugin is a
  binary `.wasm` module plus a JSON manifest naming the
  capabilities it requests. Inspecting a folder shows the
  request before anything loads; grants default to none.
  Plugins run in an interpreter sandbox with bounded memory,
  stack, and per-call execution budget, and receive nothing
  ambiently -- no filesystem, network, environment, or WASI;
  the only host functions are the capabilities the manifest
  requests and the user explicitly grants (`log`, `clock`).
  Install, enable, disable, and uninstall are explicit, and
  exports take scalar arguments or bounded UTF-8 text through
  guest memory. Installations live only for the session.
- Structural three-way merge in the `palim-core` library:
  two descendants of a common base merge at line or
  blank-line-separated block units, disjoint changes
  combine, and overlapping changes return as explicit
  conflicts carrying base, ours, and theirs verbatim --
  never guessed at, never dropped, and conflict markers are
  produced only on explicit request. Input size, unit count,
  and diff time are bounded; a diff that runs out of time
  degrades to a coarser replacement, which can only widen a
  conflict. The Review panel merges the open document
  against named base and theirs files, resolves each
  conflict by explicit choice, and applies only while the
  document still holds the starting text.
- Verified agent transactions in the `palim-core` library:
  a proposed set of edits, each carrying the exact text it
  expects to replace and optionally a whole-document
  SHA-256 precondition, is validated in full before anything
  is applied as one undo step; a transaction that fails
  validation changes nothing and reports every failure
  together. Rollback is verified the same way and refuses to
  run over later edits, and the multi-document form
  validates every document before touching any, with
  compensating rollback if a journal write fails partway.
  The Review panel previews proposals with their validation
  outcome, applies only on explicit approval after
  revalidation, and rolls applied transactions back through
  the verified inverse.
