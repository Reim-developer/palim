# Changelog

## 0.1.0

- Piece-table engine over a memory-mapped original buffer.
- Transactional undo and redo.
- Durable write-ahead journal with crash recovery and torn-tail
  detection.
- Atomic save with journal checkpointing.
- Tauri desktop application with a virtualized line window.
- JSONC settings in user (`~/.palim/settings.json`) and workspace
  (`.palim/settings.json`) scopes, with schema diagnostics and a
  synchronized Settings panel.
