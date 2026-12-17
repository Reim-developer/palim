# Changelog

## 0.1.0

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
  definition (F12 or Ctrl+click). Servers are discovered from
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
