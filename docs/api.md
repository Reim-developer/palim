# Palim core API reference

This document specifies the public API of `palim-core`. Positions are
byte offsets into the document. Insert and delete positions must lie on
UTF-8 character boundaries; violations return an error rather than
splitting a character. The document model is always UTF-8; files in
other encodings are transcoded on open and encoded back on save.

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
| `undo()`, `redo()`, `can_undo()`, `can_redo()`, `undo_depth()`, `redo_depth()` | Transactional undo and redo, with available step counts |
| `peek_undo()`, `peek_redo()` | Effective edits an undo or redo would apply, without applying them |
| `bytes_range(range)`, `text_range(range)`, `text()` | Materialize a range or the whole document |
| `write_to(writer)` | Stream the document piece by piece |
| `line_count()`, `line_range(line)`, `line_text(line)`, `line_start(line)`, `line_at_offset(offset)` | Sparse line index: checkpoints every 64 KiB, built on demand with a SIMD newline scan and updated incrementally by edits, so index memory is O(bytes / 64 KiB), not O(lines). An empty document is one empty line and a trailing newline adds a final empty line; line text excludes the newline |
| `lines_text(start, count)` | A window of lines in one sequential pass: the virtual-scroll fetch |
| `append_external(text)` | Append text that arrived from outside the editor, without recording undo |
| `line_index_checkpoints()` | Checkpoint count of the built index, for verifying its memory bound |
| `find_all(needle)` | Byte positions of non-overlapping matches, including matches spanning piece boundaries. Pieces are searched in place with `memmem`; the document is never copied |
| `matching_lines(needle)` | Ascending numbers of lines containing `needle`, each once: the log-filter index, computed in one pass |

## `ByteSource`

The trait behind the original buffer. `as_slice()` returns the source
bytes; `release_range(start, length)` drops resident pages after a
scan and defaults to a no-op. Implemented for `Vec<u8>` (owned
buffers) and for the memory-mapped file type, whose implementation
releases pages of large mappings so a full-document scan does not
leave the file resident.

## `Edit`

One primitive edit: `Insert { position, text }` or
`Delete { position, text }`, where a delete carries the removed text.
`inverse()` returns the edit that undoes it; `position()` returns its
byte position.

## `Journal`

An append-only, checksummed, write-ahead edit journal. The header
carries a `BaseFingerprint` of the document state the edits apply
to; each record is one transaction: length, CRC-32 of the payload,
encoded edits. Recovery validates transactions against the text
and discards a journal whose base no longer matches.

| Operation | Specification |
| --- | --- |
| `Journal::open(path, base)` | Open or create the journal for appending |
| `append(edits)` | Append one transaction and flush with `sync_data` before returning |
| `checkpoint(base)` | Rewrite the header for the saved base after a successful save, and flush |
| `Journal::truncate_to(path, valid_bytes, base)` | Drop a torn tail so later appends stay reachable |
| `Journal::reset(path, base)` | Rewrite as an empty journal for `base`, discarding every transaction |
| `Journal::replay(path)` | Validate and return the valid transaction prefix; parsing stops at the first incomplete or checksum-failing record and reports `torn_tail` |

## `Document`

A document: memory-mapped content, piece table, and journal at
`<path>.palim-journal`. An untitled document has no path and no
journal until its first `save_as`; its edits are not durable
before then.

| Operation | Specification |
| --- | --- |
| `Document::open(path)` | Detect the encoding, map plain UTF-8 (transcode other encodings), and replay the journal, restoring unsaved state and undo history |
| `Document::open_with_encoding(path, encoding)` | Open interpreting the bytes as `encoding`, ignoring detection |
| `Document::untitled()` | Empty document with no path and no journal |
| `encoding()`, `detection()`, `had_decode_errors()` | Save encoding, how it was decided (byte order mark, valid UTF-8, heuristic, user), and whether decoding replaced invalid sequences |
| `set_encoding(encoding)` | Convert on the next save; text is unchanged, unmappable characters fail the save |
| `reopen_with_encoding(encoding)` | Re-read the file under `encoding`, discarding unsaved edits and the journal |
| `line_ending()`, `set_line_ending(eol)` | Detected LF/CRLF style; conversion applies on save |
| `replace_all(needle, replacement)` | Replace every occurrence as one journaled transaction; returns the count |
| `insert`, `delete`, `apply_transaction` | Journal first, then apply; a journal failure leaves the document unchanged |
| `undo()`, `redo()` | Journal the effective inverse or forward edits, then apply |
| `save()` | Atomic save: temporary file, flush, rename, directory flush, journal checkpoint. `NoPath` while untitled |
| `save_as(path)` | Atomic save under `path` and bind to it; journaling moves to the new path, old and stale target journals are checkpointed |
| `poll_external_append()` | Tail following: fold externally appended plain-UTF-8 bytes into a clean document, reading only the new bytes. Returns `TailPoll::Unchanged`, `Appended { bytes, lines }`, or `Changed` when the file is not a clean append; a trailing partial UTF-8 character waits for the next poll |
| `discard_journal()` | Checkpoint the journal without saving, so reopening does not recover unsaved edits |
| `recovery()`, `is_dirty()`, `has_journaled_edits()`, `exists_on_disk()`, `detection_label()`, `path()`, `is_untitled()`, `len()`, `is_empty()`, `table()` | State accessors; `path()` is `None` while untitled |

## Encoding

`TextEncoding` covers UTF-8 (with or without BOM), UTF-16 LE/BE,
UTF-32 LE/BE, Windows-1252, Windows-1258, Shift_JIS, GBK, Big5, and
EUC-KR. `detect(sample)` returns the encoding and a `Detection`
stating how it was decided; a heuristic result is a guess the user
can override. Legacy Vietnamese combining marks are composed on
decode and decomposed on encode, so Windows-1258 text round-trips.
`LineEnding` detects and applies LF or CRLF.

## Errors

All fallible operations return `palim_core::Result<T>` with
`palim_core::Error`: I/O failures, invalid positions or ranges,
positions splitting a UTF-8 character, invalid UTF-8 materialization,
edits exceeding the journal record format, and characters the target
encoding cannot represent (`Unmappable`), and saving or reopening
an untitled document (`NoPath`).

## Settings files

Settings are JSONC documents in two scopes. User settings live
at `~/.palim/settings.json`, with `PALIM_HOME` replacing
`~/.palim` when set. Workspace settings live at
`<workspace>/.palim/settings.json`, where the workspace root is
the nearest ancestor of the open document that already has one,
or the document's directory when none does. Workspace settings
override user settings, which override the defaults. Parsing,
schema validation, and merging are specified by the
`@palim/settings` package and its `settings.schema.json`; the
core owns paths and durable replacement:

| Operation | Specification |
| --- | --- |
| `user_settings_path()` | `$PALIM_HOME/settings.json`, else `~/.palim/settings.json`; error when no home is known |
| `workspace_settings_path(hint)` | Nearest ancestor `.palim/settings.json` of the hint document, else `<document directory>/.palim/settings.json`; creates nothing |
| `load_settings(hint)` | Both documents; missing files load empty with `exists == false`; journaled unsaved edits are replayed read-only, so they apply after a restart |
| `write_settings(scope, text, hint)` | Atomic replacement: temporary file, flush, rename, directory flush; parent directories are created |
| `ensure_settings(scope, hint)` | Creates the JSONC template when missing; returns current content either way |
| `SettingsScope::label()`, `from_label(label)` | `"user"` and `"workspace"` labels for the frontend |

The settings shape is one object with an `editor` object
(`tabSize` 1-16, `insertSpaces`), a `terminal` object
(`shell`, `args`, `scrollback`), and a `keyBindings` array of
`{ "command", "keys", "scope"? }` entries. Configuration is
declarative JSONC only; no settings file is executed.
`terminal.shell` and `terminal.args` name a program to
execute, and the `toggleTerminal` and `newTerminal` key
bindings start or reveal a session, so only user settings
may set them: a workspace value is ignored with a
diagnostic, and a shell and its arguments never compose
across layers. Diagnostics are capped at 500 per document,
with the omitted remainder summarized in one diagnostic;
producing them is linear in the document size.

## Structural merge

`merge3(base, ours, theirs, options)` performs a three-way
merge over structural units: `MergeUnit::Line` (terminator
included, so a trailing-newline change is a change) or
`MergeUnit::Block` (blank-line-separated paragraphs).
Disjoint and adjacent changes combine; identical changes are
taken once; overlapping changes, delete-versus-edit, and
different insertions at one point become explicit
`MergeConflict` values carrying the base, ours, and theirs
text verbatim. No conflict markers are inserted implicitly:
`render_with_markers(labels)` is opt-in, and
`resolve(&[Resolution])` requires exactly one resolution
(`Ours`, `Theirs`, `Base`, or `Custom`) per conflict.
Segment base ranges partition the base, so every base unit
is accounted for exactly once and no text is silently lost.
Inputs are bounded by `MergeOptions` (16 MiB per input,
200000 units, a 5 second diff deadline by default); an
expired deadline can only widen conflicts, never drop text.
The merge is unit-structural, not syntax-aware. In the
editor, the Review panel starts a merge session with the
open document as ours and named base and theirs files,
shows bounded previews drawn on one total budget with exact
byte counts, and applies one explicit resolution per
conflict through a verified transaction guarded by the
starting text; a document that moved on refuses the apply
and keeps the session. Sessions, proposals, and applied
records are each capped in count and bytes, applying claims
its session atomically so a double apply finds nothing, and
an applied record can be discarded explicitly when its
rollback is no longer wanted.

## Verified transactions

A `VerifiedTransaction` is a set of edits in original
coordinates, each carrying the exact `expected` text it
replaces, with an optional SHA-256 `ContentHash`
precondition over the whole document. Validation checks
every edit before any is applied and reports all failures
together: precondition or expected-text mismatch, overlap,
no-op edits, out-of-range or character-splitting positions,
and limit violations (10000 edits, 16 MiB of replacement
and of expected text by default). A rejected transaction
changes nothing, including undo history and the journal.
`Document::apply_verified` applies as one journaled undo
step and returns an `AppliedTransaction` whose verified
inverse powers `rollback()`, which refuses when the
document has moved since application.
`MultiDocumentTransaction` validates every document before
applying to any; a failure partway rolls already-applied
documents back through their verified inverses. This is
validate-all with compensating rollback, not cross-file
atomicity. In the editor, a pasted proposal is parsed
strictly -- explicit title and precondition, no unknown
fields, bounded size -- stored for review with its
verification outcome, revalidated and applied only on
approval, discarded explicitly, and rolled back through the
verified inverse, whose record can be re-applied the same
way.

## Plugins

Plugins are binary WebAssembly modules with a JSON
manifest (`name`, `version`, `api`, `entry`, `capabilities`,
optional `limits`). Inspecting a folder reads its manifest
without loading anything, so the requested capabilities are
visible before grants are chosen; installing loads with an
explicit grant set -- all-or-nothing, so every requested
capability must be granted -- enabling reloads a disabled
plugin from its folder with the same grants, disabling
drops the instance, and uninstalling removes the record;
files on disk are never touched and grants are never
persisted. Enabled plugins share one aggregate declared
memory budget, and a module exporting more than the export
cap is refused at load. The capability vocabulary is `log` and
`clock`; filesystem, network, and environment access do
not exist to grant, and there is no WASI layer. Every
import is audited by name and exact signature before
instantiation. Execution is bounded by fuel, memory
(16 MiB by default, 64 MiB ceiling), table, and log-buffer
limits; manifest overrides outside the bounds are rejected,
never silently clamped. Calls pass scalar arguments or
bounded UTF-8 text
(at most 1 MiB each way) through guest memory: the guest
exports `memory` and `palim_alloc`, the target takes
`(ptr, len)` and returns a packed `(ptr, len)`, and an
optional `palim_free` releases buffers. Hostile ranges and
non-UTF-8 results are refused.

## Database sessions

The Database panel opens SQLite files read-only or
writable (explicit; the file must already exist) and
connects to PostgreSQL with explicit host, port, database,
user, password, TLS mode, and write flag. Read-only is the
default everywhere. Statement classification guards both
paths in every session: the query path accepts reads only
(no writes, DDL, session or transaction control, locking
reads, or stateful functions, including inside CTEs and
`EXPLAIN`), and the execute path accepts writes only, so a
read cannot slip through as a write or the reverse. A
PostgreSQL query also runs inside a read-only transaction
when no explicit transaction is open, and the statement
timeout is reasserted inside every transaction, so neither
can be switched off by statement text. TLS is required with
certificate and hostname verification unless the config
explicitly disables it; there is no insecure mode, and
passwords live only in the session. Pages hold at most 1000
rows with the cap and any cell truncation reported; cell
previews are bounded before materialization, so a huge
value never crosses whole. Schema listings are capped at
1000 objects with truncation reported, and closing rolls an
open transaction back.

## Git panel

The desktop application reads and writes the repository
containing the workspace folder through libgit2 (the `git2`
crate, with SSH transports in every build and HTTPS on
non-Windows builds). Every action runs off the UI thread. A folder outside any
repository is a plain state, not an error, and the browser
preview reports Git as unavailable. Repository code is never
executed: hooks, external diff drivers, textconv, and
clean/smudge filter drivers from repository configuration do
not run, so commits skip hooks and staging does not create
Git LFS pointers. Settings cannot configure Git behavior, and
the `panelGit` binding only opens the panel.

| Aspect | Specification |
| --- | --- |
| Status | Branch (or detached short id, or the unborn branch before the first commit), upstream name with ahead/behind counts, the operation in progress (merge, rebase, cherry-pick, revert, bisect), and staged, unstaged, untracked, and conflicted entries with true totals. At most 2000 entries cross to the interface; truncation is reported. Reading status never writes the index. Entry paths are repository-relative; a path that is not valid UTF-8 is listed lossy and cannot be staged or diffed from the panel |
| Diff | One file at a time: HEAD against the index when staged, the index against the working tree (untracked content included) when unstaged. At most 2000 lines and 256 KiB of text, each line at most 1000 characters, with truncation reported; binary files carry no content lines. The delta is found by exact path, never a pathspec, so glob characters in a file name cannot match neighbors |
| Stage | Explicit, per named path: a present file is added to the index, a missing one is staged as a deletion, and both sides of a rename move together. Ignored files are refused. Absolute paths, `..` segments, backslashes, and anything under `.git` are refused. The index is written once after every path applies, so a failure partway leaves it untouched |
| Unstage | Explicit, per named path: the index entry is restored from HEAD, or removed when HEAD has no such path. A conflicted path is refused |
| Commit | Exactly what is staged, with the message as written (at most 10000 characters); nothing is staged implicitly. Refused when nothing is staged, when conflicts remain, when a rebase, cherry-pick, revert, or bisect is in progress, or when no `user.name`/`user.email` identity is configured. A merge in progress commits with both parents and clears the merge state. Hooks do not run |
| Branches | Listed local first, at most 500 with truncation reported, each marked merged or not against HEAD. Create names the branch and whether to switch to it, and a failed switch removes the branch it just created; switch uses a safe checkout and refuses to overwrite uncommitted changes, never stashing implicitly; delete refuses the current branch and an unmerged branch unless unmerged deletion is explicitly confirmed. Remote-tracking branches are listed for context and are not switched to or deleted here |
| Stash | Push names its message (kept as written) and whether untracked files and the index are included; pop and drop name an entry by its commit id as well as its index, so a stale index refuses instead of acting on a different entry. Indices shift after every action, so the list refreshes |
| Fetch and push | One named remote per action (at most 100 listed), with credentials supplied for that action only and never stored: none, HTTPS username and password, an SSH key file, or the SSH agent. Credentials are pinned to the remote's configured host and scheme: HTTPS credentials go only over HTTPS, SSH credentials only over SSH, and a local-path remote receives none. One credential offer per action, connect and inactivity timeouts apply, and certificate verification is libgit2's default, never overridden. Fetch uses the configured refspecs, pruning only when asked. Push sends one local branch to the same-named remote branch, never forced, and sets the upstream only when asked; if setting the upstream fails after the push lands, the report says the push landed. Remote URLs are shown with all userinfo redacted. An HTTPS remote on a Windows build fails with the transport error rather than downgrading |
| Refresh | On panel open, on workspace change, after every action, and on the refresh button. There is no file watcher; fetch and push run only as explicit actions |

## Integrated terminal

The desktop application runs real shell sessions over a
pseudo-terminal (Unix PTY, Windows ConPTY); output and exit
are delivered as events. Flow control is
end to end: input crosses a bounded writer queue, output
crosses a bounded queue in chunks of at most 16 KiB with at
most eight unacknowledged chunks in flight, and the
interface acknowledges a chunk only after the emulator has
processed it. A program that produces output faster than
the interface consumes it, or that does not read input,
blocks on the pseudo-terminal instead of growing an
unbounded queue in either process, and the interface stays
responsive.

| Aspect | Specification |
| --- | --- |
| Shell | `terminal.shell` and `terminal.args` are user settings only and run exactly as written, with no implicit flags and no trimming; a login shell is requested explicitly, for example `"args": ["-l"]`. Each value is at most 4096 UTF-8 bytes and there are at most 32 arguments. Empty `shell` selects the user's shell from `SHELL` on Unix when it still exists (falling back to `/bin/sh`) and PowerShell on Windows (falling back to an existing `COMSPEC`, then `cmd.exe`) |
| Working directory | The workspace root when one is open, else the home directory. An explicit directory that does not exist is an error, never a silent fallback |
| Environment | The inherited environment plus `TERM=xterm-256color` and `COLORTERM=truecolor` |
| Sessions | At most 16, exited ones included until closed; the interface refuses a seventeenth tab plainly and the backend reserves slots so concurrent spawns cannot race past the cap. Ids are stable and never reused. Writing to an exited or unknown session is an error; resizing an exited session is a no-op; closing twice is an error |
| Close | Closing a tab, and exiting the application, terminates the process tree as far as the platform lets it be identified. On Linux every process still in the shell's session is signalled individually through a pidfd (`SIGHUP`, then `SIGKILL` after a grace period, grandchildren in their own job groups included), verified against the leader's recorded start time before each signal and each rescan, so a leader pid reused after the shell exited is never signalled; without a recorded start time nothing is signalled, because identity cannot be verified. On other Unix platforms only the shell's process group is signalled, and only while the shell still runs. On Windows the job object is terminated, and a session that cannot be assigned to a job object fails to start with a plain error instead of running without tree cleanup; the shell is assigned after it spawns, so a grandchild spawned before assignment, or by a shell that exits instantly, can escape the job. A program that starts its own session with `setsid` escapes cleanup on Unix. Terminations still in their grace period when the application quits are finished on exit, and the grace period is skipped when every session has already exited |
| Size | Columns clamp to 2-1000 and rows to 1-500; zero and oversized requests clamp instead of failing. Input and resizes during spawn are queued in order and the size is resynchronized before queued input is released |
| Input | At most 64 KiB per write; larger pastes are chunked by the interface and a larger write is refused, never truncated. A full writer queue is a plain error the interface retries while the session is alive; queued input is bounded and a paste beyond the bound is refused with a message |
| Output | The exit event follows output that was buffered when the process ended, but waits at most two seconds for acknowledgements from a slow consumer; output a grandchild writes afterwards, and output still unacknowledged at that bound, is still delivered, after the exit. Acknowledgements clamp to the highest sequence actually sent. Output that arrives before its tab is known waits in a bounded buffer; overflow or expiry there is recorded by sequence, reported once when the tab appears, and acknowledged then, so delivery stalls only until the tab appears and never permanently, even when every early chunk was dropped. The exit code is absent when the process died by signal, and the signal is named |
| Scrollback | `terminal.scrollback` lines per session, 0-100000, default 5000, within a total of 100000 lines across all sessions |
| Keys | Ctrl+` toggles the panel and Ctrl+Alt+` starts a session; both are rebindable commands in user settings only (`toggleTerminal`, `newTerminal`) and work as a chord or a sequence of up to three chords in either binding scope, from the emulator and from panel chrome, without reaching the shell. A pending sequence prefix expires after one second, so a stale prefix never eats a later key, and a lone modifier does not cancel it, so a modified second or third chord completes the sequence; a binding shadowed by a longer sequence is diagnosed in settings and in the Settings panel, naming the mode where the shadowing is live. Inside the terminal, other keys belong to the shell; panel chrome keeps its own keys and global commands. Ctrl+Shift+C copies the selection and does nothing without one, Ctrl+Shift+V pastes, Ctrl+C interrupts |
| Links | Only `http`, `https`, and `mailto` links open, including OSC 8 hyperlinks; other schemes are blocked with a message, and a link that cannot be opened says so |
| Panel | The separator is focusable and resizes with the arrow, PageUp, PageDown, Home, and End keys; tabs support arrow, Home, End, and Delete keys; the panel reclamps to the viewport and focus returns to the editor or the neighboring session when a tab or the panel closes |
