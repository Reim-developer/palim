# Palim core API reference

This document specifies the public API of `palim-core`. Positions are
byte offsets into the document. Insert and delete positions must lie on
UTF-8 character boundaries; violations return an error rather than
splitting a character.

## `PieceTable`

A piece-table buffer over an original buffer (owned or memory-mapped)
and an append-only add buffer.

| Operation | Specification |
| --- | --- |
| `PieceTable::from_text(text)` | Buffer holding `text` |
| `PieceTable::from_bytes(bytes)` | Buffer holding owned bytes, assumed UTF-8 |
| `PieceTable::open_mapped(path)` | Buffer memory-mapping the file; empty files open empty. External truncation of a mapped file can fault on read |
| `len()`, `is_empty()`, `piece_count()` | Size in bytes and piece count |
| `insert(position, text)` | Inserts and records one undo step; returns the `Edit` |
| `delete(range)` | Deletes and records one undo step; the returned `Edit` carries the removed text |
| `prepare_insert`, `prepare_delete` | Validate and build an `Edit` without applying it, for write-ahead journaling |
| `apply_recorded(edit)`, `apply_transaction(edits)` | Apply prepared edits as one undo step |
| `begin_transaction`, `commit_transaction` | Group subsequent edits into one undo step |
| `undo()`, `redo()`, `can_undo()`, `can_redo()` | Transactional undo and redo |
| `peek_undo()`, `peek_redo()` | Effective edits an undo or redo would apply, without applying them |
| `bytes_range(range)`, `text_range(range)`, `text()` | Materialize a range or the whole document |
| `write_to(writer)` | Stream the document piece by piece |
| `line_count()`, `line_range(line)`, `line_text(line)`, `line_start(line)` | Line index, built on demand and invalidated by edits; a trailing newline adds no empty line |
| `find_all(needle)` | Byte positions of non-overlapping matches, including matches spanning piece boundaries |

## `Edit`

One primitive edit: `Insert { position, text }` or
`Delete { position, text }`, where a delete carries the removed text.
`inverse()` returns the edit that undoes it; `position()` returns its
byte position.

## `Journal`

An append-only, checksummed, write-ahead edit journal. Each record is
one transaction: length, CRC-32 of the payload, encoded edits.

| Operation | Specification |
| --- | --- |
| `Journal::open(path)` | Open or create the journal for appending |
| `append(edits)` | Append one transaction and flush with `sync_data` before returning |
| `checkpoint()` | Truncate to the header after a successful save, and flush |
| `Journal::replay(path)` | Validate and return the valid transaction prefix; parsing stops at the first incomplete or checksum-failing record and reports `torn_tail` |

## `Document`

A file-backed document: memory-mapped content, piece table, and
journal at `<path>.palim-journal`.

| Operation | Specification |
| --- | --- |
| `Document::open(path)` | Map the file (missing files open empty) and replay the journal, restoring unsaved state and undo history |
| `insert`, `delete`, `apply_transaction` | Journal first, then apply; a journal failure leaves the document unchanged |
| `undo()`, `redo()` | Journal the effective inverse or forward edits, then apply |
| `save()` | Atomic save: temporary file, flush, rename, directory flush, journal checkpoint |
| `recovery()`, `is_dirty()`, `path()`, `len()`, `is_empty()`, `table()` | State accessors |

## Errors

All fallible operations return `palim_core::Result<T>` with
`palim_core::Error`: I/O failures, invalid positions or ranges,
positions splitting a UTF-8 character, invalid UTF-8 materialization,
and edits exceeding the journal record format.
