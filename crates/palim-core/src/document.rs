use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::buffer::{Edit, PieceTable};
use crate::encoding::{detect, Detection, LineEnding, TextEncoding};
use crate::error::{Error, Result};
use crate::journal::{BaseFingerprint, Journal};

/// Bytes sampled from the head of a file for encoding detection.
const DETECTION_SAMPLE: usize = 256 * 1024;

/// Sequence making temporary save files unique within the process:
/// several documents may save into the same directory.
static SAVE_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What journal recovery found when a document was opened.
#[derive(Clone, Copy, Debug, Default)]
pub struct Recovery {
    /// Transactions replayed from the journal.
    pub transactions: usize,
    /// Whether a torn journal tail was ignored.
    pub torn_tail: bool,
    /// Whether the journal belonged to different file content and
    /// was discarded instead of replayed.
    pub conflict: bool,
}

/// Outcome of polling the file behind a document for growth,
/// the tail-follow path for log files.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TailPoll {
    /// The file is unchanged since the last poll or save.
    Unchanged,
    /// The file grew by appending; the new text is in the
    /// document. `lines` counts newlines in the appended text.
    Appended {
        /// Bytes consumed from the file.
        bytes: usize,
        /// Newlines in the appended text.
        lines: usize,
    },
    /// The file shrank, was replaced, changed in place, is not
    /// plain UTF-8, or the document has unsaved edits: tail
    /// following cannot safely continue. The document is
    /// unchanged; reopening is the recovery path.
    Changed,
}

/// A text document backed by a piece table and, once it has a
/// path, a write-ahead journal.
///
/// Every edit, undo, and redo is appended to the journal and flushed
/// before it is applied in memory. If the process dies before saving,
/// reopening the document replays the journal and restores the exact
/// unsaved state, including undo history for the replayed transactions.
/// Saving writes a temporary file in the same directory, flushes it,
/// renames it over the original, flushes the directory, and only then
/// checkpoints (truncates) the journal.
///
/// An untitled document (see [`Document::untitled`]) has no path and
/// no journal: its edits are not durable until the first
/// [`Document::save_as`], which binds it to a path and starts
/// journaling from there.
#[allow(clippy::struct_excessive_bools)] // Independent state flags.
pub struct Document {
    table: PieceTable,
    journal: Option<Journal>,
    path: Option<PathBuf>,
    recovery: Recovery,
    journaled_transactions: usize,
    dirty: bool,
    exists_on_disk: bool,
    detection_sampled: bool,
    encoding: TextEncoding,
    detection: Detection,
    decode_errors: bool,
    line_ending: LineEnding,
    saved_line_ending: LineEnding,
    /// File size at last open, save, or tail poll.
    disk_len: u64,
    /// File modification time at the same moments.
    disk_modified: Option<std::time::SystemTime>,
}

impl Document {
    /// Default journal path for a document path: the document path with
    /// `.palim-journal` appended.
    #[must_use]
    pub fn journal_path_for(path: &Path) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(".palim-journal");
        PathBuf::from(name)
    }

    /// Opens the document at `path`, detecting its encoding,
    /// memory-mapping plain UTF-8 content (other encodings are
    /// transcoded to UTF-8 in memory), and replaying any journal
    /// left by a previous session. A missing file opens as an empty
    /// UTF-8 document that will be created on save.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file or journal cannot be read.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_inner(path, None)
    }

    /// Opens the document at `path` interpreting its bytes as
    /// `encoding`, whatever detection would have guessed.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file or journal cannot be read.
    pub fn open_with_encoding(path: &Path, encoding: TextEncoding) -> Result<Self> {
        Self::open_inner(path, Some(encoding))
    }

    /// Creates an empty untitled document: no path, no journal,
    /// UTF-8, LF. Edits are in memory only until
    /// [`Document::save_as`] binds the document to a path.
    #[must_use]
    pub fn untitled() -> Self {
        Self {
            table: PieceTable::from_bytes(Vec::new()),
            journal: None,
            path: None,
            recovery: Recovery::default(),
            journaled_transactions: 0,
            dirty: false,
            exists_on_disk: false,
            detection_sampled: false,
            encoding: TextEncoding::Utf8,
            detection: Detection::ValidUtf8,
            decode_errors: false,
            line_ending: LineEnding::Lf,
            saved_line_ending: LineEnding::Lf,
            disk_len: 0,
            disk_modified: None,
        }
    }

    fn open_inner(path: &Path, forced: Option<TextEncoding>) -> Result<Self> {
        let journal_path = Self::journal_path_for(path);
        let replay = Journal::replay(&journal_path)?;
        let (mut table, encoding, detection, decode_errors) = load(path, forced)?;
        let base = fingerprint(&table, encoding);
        let conflict = replay
            .base
            .as_ref()
            .is_some_and(|journal_base| *journal_base != base);
        let mut transactions = 0;
        let mut torn_tail = replay.torn_tail;
        if conflict {
            /* The file changed since journaling: replaying would
             * corrupt it. Discard the journal and say so. */
            Journal::reset(&journal_path, &base)?;
        } else {
            for (index, edits) in replay.transactions.iter().enumerate() {
                if !table.validate_transaction(edits) {
                    torn_tail = true;
                    let keep = if index == 0 {
                        replay.header_bytes
                    } else {
                        replay.transaction_ends[index - 1]
                    };
                    Journal::truncate_to(&journal_path, keep, &base)?;
                    break;
                }
                table.apply_transaction(edits);
                transactions += 1;
            }
            if torn_tail && transactions == replay.transactions.len() {
                /* Drop the torn bytes so new appends stay
                 * reachable by the next recovery. */
                Journal::truncate_to(&journal_path, replay.valid_bytes, &base)?;
            }
        }
        let journal = Journal::open(&journal_path, &base)?;
        let line_ending = detect_line_ending(&table);
        let metadata = std::fs::metadata(path).ok();
        let detection_sampled = forced.is_none()
            && metadata
                .as_ref()
                .is_some_and(|meta| meta.len() > DETECTION_SAMPLE as u64);
        Ok(Self {
            table,
            journal: Some(journal),
            path: Some(path.to_path_buf()),
            recovery: Recovery {
                transactions,
                torn_tail,
                conflict,
            },
            journaled_transactions: transactions,
            dirty: transactions > 0,
            exists_on_disk: path.exists(),
            detection_sampled,
            encoding,
            detection,
            decode_errors,
            line_ending,
            saved_line_ending: line_ending,
            disk_len: metadata.as_ref().map_or(0, fs::Metadata::len),
            disk_modified: metadata.and_then(|meta| meta.modified().ok()),
        })
    }

    /// Encoding the document will be saved in.
    #[must_use]
    pub const fn encoding(&self) -> TextEncoding {
        self.encoding
    }

    /// How the encoding was decided: byte order mark, valid UTF-8,
    /// heuristic guess, or explicit user choice.
    #[must_use]
    pub const fn detection(&self) -> Detection {
        self.detection
    }

    /// Detection basis as a label, naming the sample limit when
    /// only the head of a large file was examined.
    #[must_use]
    pub fn detection_label(&self) -> String {
        if self.detection_sampled
            && matches!(self.detection, Detection::ValidUtf8 | Detection::Heuristic)
        {
            format!("{} (first 256 KiB sampled)", self.detection.label())
        } else {
            self.detection.label().to_owned()
        }
    }

    /// Whether the document's path exists on disk. A missing file
    /// opens empty and clean, but is not saved until written.
    #[must_use]
    pub const fn exists_on_disk(&self) -> bool {
        self.exists_on_disk
    }

    /// Whether decoding replaced invalid sequences with U+FFFD.
    /// Saving such a document does not reproduce the original bytes.
    #[must_use]
    pub const fn had_decode_errors(&self) -> bool {
        self.decode_errors
    }

    /// Converts the document to `encoding` on the next save. The
    /// text itself is unchanged; only its on-disk representation
    /// changes. Marks the document dirty when the encoding changes.
    pub fn set_encoding(&mut self, encoding: TextEncoding) {
        if encoding != self.encoding {
            self.encoding = encoding;
            self.detection = Detection::UserSpecified;
            self.dirty = true;
        }
    }

    /// Re-reads the file from disk interpreting its bytes as
    /// `encoding`, discarding unsaved edits and the journal. This
    /// is the recovery path when detection guessed wrong: the
    /// journaled edits were positions in the old interpretation and
    /// cannot be replayed into the new one.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be read or the
    /// journal cannot be checkpointed.
    pub fn reopen_with_encoding(&mut self, encoding: TextEncoding) -> Result<()> {
        let path = self.path.clone().ok_or(Error::NoPath)?;
        let (table, encoding, detection, decode_errors) = load(&path, Some(encoding))?;
        if let Some(journal) = &mut self.journal {
            journal.checkpoint(&fingerprint(&table, encoding))?;
        }
        self.exists_on_disk = path.exists();
        self.detection_sampled = false;
        self.line_ending = detect_line_ending(&table);
        self.saved_line_ending = self.line_ending;
        self.table = table;
        self.encoding = encoding;
        self.detection = detection;
        self.decode_errors = decode_errors;
        self.recovery = Recovery::default();
        self.journaled_transactions = 0;
        self.dirty = false;
        self.note_disk_state();
        Ok(())
    }

    /// Line ending style the document will be saved with.
    #[must_use]
    pub const fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Converts line endings to `line_ending` on the next save.
    pub fn set_line_ending(&mut self, line_ending: LineEnding) {
        if line_ending != self.line_ending {
            self.line_ending = line_ending;
            self.dirty = true;
        }
    }

    /// Replaces every non-overlapping occurrence of `needle` with
    /// `replacement` as one journaled transaction, so one undo
    /// restores the whole document. Returns the replacement count.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if journaling fails; nothing is applied.
    pub fn replace_all(&mut self, needle: &str, replacement: &str) -> Result<usize> {
        if needle == replacement {
            return Ok(0);
        }
        let positions = self.table.find_all(needle);
        if positions.is_empty() {
            return Ok(0);
        }
        let mut edits = Vec::with_capacity(positions.len() * 2);
        let (mut added, mut removed) = (0usize, 0usize);
        for position in &positions {
            // Sequential edits shift later positions by the net
            // length change of earlier replacements.
            let at = position + added - removed;
            edits.push(Edit::Delete {
                position: at,
                text: needle.to_owned(),
            });
            if !replacement.is_empty() {
                edits.push(Edit::Insert {
                    position: at,
                    text: replacement.to_owned(),
                });
            }
            added += replacement.len();
            removed += needle.len();
        }
        let count = positions.len();
        self.apply_transaction(&edits)?;
        Ok(count)
    }

    /// Path of the document file, or `None` while untitled.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Whether the document has no path yet.
    #[must_use]
    pub const fn is_untitled(&self) -> bool {
        self.path.is_none()
    }

    /// Recovery outcome from opening this document.
    #[must_use]
    pub const fn recovery(&self) -> Recovery {
        self.recovery
    }

    /// Whether there are unsaved edits.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Whether unsaved edits are in the journal. Encoding and
    /// line-ending conversions dirty the document without
    /// journaling anything, so this is narrower than
    /// [`Document::is_dirty`].
    #[must_use]
    pub const fn has_journaled_edits(&self) -> bool {
        self.journaled_transactions > 0
    }

    /// The underlying piece table.
    pub const fn table(&mut self) -> &mut PieceTable {
        &mut self.table
    }

    /// Document length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.table.len()
    }

    /// Whether the document is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    /// Write-ahead step: appends to the journal when the document
    /// has one. Untitled documents skip it; nothing is durable
    /// until the first save-as.
    fn journal_append(&mut self, edits: &[Edit]) -> Result<()> {
        if let Some(journal) = &mut self.journal {
            journal.append(edits)?;
            if !edits.is_empty() {
                self.journaled_transactions += 1;
            }
        }
        Ok(())
    }

    /// Inserts `text` at byte `position`, journaling before applying.
    ///
    /// # Errors
    ///
    /// Returns an error if the position is invalid or journaling fails;
    /// on journal failure the edit is not applied.
    pub fn insert(&mut self, position: usize, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let edit = self.table.prepare_insert(position, text)?;
        self.journal_append(std::slice::from_ref(&edit))?;
        self.table.apply_recorded(&edit);
        self.dirty = true;
        Ok(())
    }

    /// Deletes the byte `range`, journaling before applying.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is invalid or journaling fails.
    pub fn delete(&mut self, range: Range<usize>) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let edit = self.table.prepare_delete(range)?;
        self.journal_append(std::slice::from_ref(&edit))?;
        self.table.apply_recorded(&edit);
        self.dirty = true;
        Ok(())
    }

    /// Applies a batch of edits as one journaled transaction. Edits are
    /// interpreted sequentially, each against the state left by the
    /// previous one.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if journaling fails; the batch is then not
    /// applied.
    pub fn apply_transaction(&mut self, edits: &[Edit]) -> Result<()> {
        self.journal_append(edits)?;
        self.table.apply_transaction(edits);
        if !edits.is_empty() {
            self.dirty = true;
        }
        Ok(())
    }

    /// Undoes the most recent transaction, journaling the inverse edits
    /// first so recovery reproduces the undone state.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if journaling fails.
    pub fn undo(&mut self) -> Result<bool> {
        let effective = self.table.peek_undo();
        if effective.is_empty() {
            return Ok(false);
        }
        self.journal_append(&effective)?;
        let done = self.table.undo();
        if done {
            self.dirty = true;
        }
        Ok(done)
    }

    /// Redoes the most recently undone transaction, journaled first.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if journaling fails.
    pub fn redo(&mut self) -> Result<bool> {
        let effective = self.table.peek_redo();
        if effective.is_empty() {
            return Ok(false);
        }
        self.journal_append(&effective)?;
        let done = self.table.redo();
        if done {
            self.dirty = true;
        }
        Ok(done)
    }

    /// Saves atomically: write a temporary file in the same directory,
    /// flush it, rename over the original, flush the directory, then
    /// checkpoint the journal.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NoPath`] for an untitled document, or an I/O
    /// error if any step fails. On failure before the rename, the
    /// original file and journal are untouched.
    pub fn save(&mut self) -> Result<()> {
        let path = self.path.clone().ok_or(Error::NoPath)?;
        self.write_atomically(&path)?;
        if let Some(journal) = &mut self.journal {
            journal.checkpoint(&fingerprint(&self.table, self.encoding))?;
        }
        self.exists_on_disk = true;
        self.dirty = false;
        self.recovery = Recovery::default();
        self.journaled_transactions = 0;
        self.saved_line_ending = self.line_ending;
        self.note_disk_state();
        Ok(())
    }

    /// Saves under `path` and binds the document to it: the file is
    /// written atomically, journaling moves to the new path's
    /// journal, and both the old journal (its edits now live in the
    /// new file) and any stale journal left at the target by an
    /// earlier session (its edits belong to the overwritten
    /// content) are checkpointed away. Saving an untitled document
    /// this way starts its journal.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if any step fails. On failure before the
    /// rename, the document keeps its previous path and journal.
    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        if self.path.as_deref() == Some(path) {
            return self.save();
        }
        self.write_atomically(path)?;
        let base = fingerprint(&self.table, self.encoding);
        Journal::reset(&Self::journal_path_for(path), &base)?;
        let journal = Journal::open(&Self::journal_path_for(path), &base)?;
        if let Some(old) = &mut self.journal {
            // Best effort: the content is saved; a leftover old
            // journal would only offer recovery of edits that are
            // no longer unsaved.
            let _ = old.checkpoint_keep_header();
        }
        self.journal = Some(journal);
        self.path = Some(path.to_path_buf());
        self.exists_on_disk = true;
        self.dirty = false;
        self.recovery = Recovery::default();
        self.journaled_transactions = 0;
        self.saved_line_ending = self.line_ending;
        self.note_disk_state();
        Ok(())
    }

    /// Rebinds the document to `path` after the file itself was
    /// renamed or moved by the file manager operation. The
    /// journal file is expected to have moved with it (the
    /// caller moves `<old>.palim-journal` alongside), so unsaved
    /// edits stay recoverable under the new name; when no journal
    /// arrived, a fresh one starts from the current base.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the new journal cannot be opened.
    pub fn rebind_path(&mut self, path: &Path) -> Result<()> {
        let base = fingerprint(&self.table, self.encoding);
        let journal = Journal::open(&Self::journal_path_for(path), &base)?;
        self.journal = Some(journal);
        self.path = Some(path.to_path_buf());
        self.exists_on_disk = path.exists();
        self.note_disk_state();
        Ok(())
    }

    fn note_disk_state(&mut self) {
        if let Some(path) = &self.path {
            if let Ok(metadata) = fs::metadata(path) {
                self.disk_len = metadata.len();
                self.disk_modified = metadata.modified().ok();
            }
        }
    }

    /// Polls the file for appended content and folds it into the
    /// document: the `tail -f` path. Only the new bytes are read,
    /// the line index extends incrementally, and nothing is
    /// journaled or recorded for undo. A trailing partial UTF-8
    /// character is left for the next poll. Anything that is not
    /// a clean append of plain UTF-8 to a clean document reports
    /// [`TailPoll::Changed`] and leaves the document untouched.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be stat'ed or read.
    pub fn poll_external_append(&mut self) -> Result<TailPoll> {
        let Some(path) = self.path.clone() else {
            return Ok(TailPoll::Changed);
        };
        if self.dirty || !self.encoding.is_plain_utf8() {
            return Ok(TailPoll::Changed);
        }
        let metadata = fs::metadata(&path)?;
        let len = metadata.len();
        if len == self.disk_len {
            let modified = metadata.modified().ok();
            return Ok(if modified == self.disk_modified {
                TailPoll::Unchanged
            } else {
                TailPoll::Changed
            });
        }
        if len < self.disk_len {
            return Ok(TailPoll::Changed);
        }
        let mut file = File::open(&path)?;
        /* Append-only check: the tail of the known content must
         * still be where it was. A replaced or rewritten file
         * fails here instead of corrupting the document. */
        let sample = usize::try_from(self.disk_len.min(64 * 1024)).unwrap_or(0);
        if sample > 0 {
            let from = self.disk_len - sample as u64;
            let mut on_disk = vec![0_u8; sample];
            file.seek(SeekFrom::Start(from))?;
            file.read_exact(&mut on_disk)?;
            let known = self
                .table
                .bytes_range(usize::try_from(from).unwrap_or(0)..self.table.len())
                .unwrap_or_default();
            if on_disk != known {
                return Ok(TailPoll::Changed);
            }
        }
        file.seek(SeekFrom::Start(self.disk_len))?;
        let mut appended = Vec::new();
        file.read_to_end(&mut appended)?;
        let text = match std::str::from_utf8(&appended) {
            Ok(text) => text.to_owned(),
            Err(error) if error.error_len().is_none() => {
                /* Writer is mid-character; consume the valid
                 * prefix and leave the rest for the next poll. */
                String::from_utf8_lossy(&appended[..error.valid_up_to()]).into_owned()
            }
            Err(_) => return Ok(TailPoll::Changed),
        };
        if text.is_empty() {
            return Ok(TailPoll::Unchanged);
        }
        let lines = memchr::memchr_iter(b'\n', text.as_bytes()).count();
        let bytes = text.len();
        self.table.append_external(&text);
        self.disk_len += bytes as u64;
        self.disk_modified = metadata.modified().ok();
        self.exists_on_disk = true;
        if let Some(journal) = &mut self.journal {
            journal.checkpoint(&fingerprint(&self.table, self.encoding))?;
        }
        Ok(TailPoll::Appended { bytes, lines })
    }

    /// Discards the journal without saving, so reopening the file
    /// does not recover the unsaved edits. This is the explicit
    /// "do not save" path when a dirty document is closed; the
    /// in-memory text is unchanged.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the journal cannot be checkpointed.
    pub fn discard_journal(&mut self) -> Result<()> {
        if let Some(journal) = &mut self.journal {
            journal.checkpoint_keep_header()?;
        }
        self.journaled_transactions = 0;
        Ok(())
    }

    /// Encodes and writes the document to `path` atomically,
    /// without touching path binding, journal, or dirty state.
    fn write_atomically(&self, path: &Path) -> Result<()> {
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        // Encode before touching the file: an unmappable character
        // must fail the save with the original and journal intact.
        let encoded = if self.encoding.is_plain_utf8() && self.line_ending == self.saved_line_ending
        {
            None
        } else {
            let text = self.table.text()?;
            let text = if self.line_ending == self.saved_line_ending {
                text
            } else {
                self.line_ending.apply(&text)
            };
            Some(self.encoding.encode(&text)?)
        };
        fs::create_dir_all(&directory)?;
        let sequence = SAVE_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp_path = directory.join(format!(".palim-save-{}-{sequence}", std::process::id()));
        let written = (|| -> Result<()> {
            let mut temp = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&temp_path)?;
            match &encoded {
                Some(bytes) => temp.write_all(bytes)?,
                None => self.table.write_to(&mut temp)?,
            }
            temp.flush()?;
            temp.sync_data()?;
            Ok(())
        })();
        if let Err(error) = written {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        fs::rename(&temp_path, path)?;
        sync_directory(&directory)?;
        Ok(())
    }
}

/// Base identity of a decoded document for its journal header.
fn fingerprint(table: &PieceTable, encoding: TextEncoding) -> BaseFingerprint {
    let len = table.len();
    let sample = len.min(64 * 1024);
    let head = table.bytes_range(0..sample).unwrap_or_default();
    let tail = table
        .bytes_range(len.saturating_sub(sample)..len)
        .unwrap_or_default();
    BaseFingerprint::of_text(len, &head, &tail, encoding.label())
}

/// Loads a file into a piece table of UTF-8 text. Plain UTF-8
/// stays memory-mapped; anything else is read and transcoded.
fn load(
    path: &Path,
    forced: Option<TextEncoding>,
) -> Result<(PieceTable, TextEncoding, Detection, bool)> {
    if !path.exists() {
        return Ok((
            PieceTable::from_bytes(Vec::new()),
            forced.unwrap_or(TextEncoding::Utf8),
            forced.map_or_else(|| Detection::ValidUtf8, |_| Detection::UserSpecified),
            false,
        ));
    }
    let (encoding, detection) = if let Some(encoding) = forced {
        (encoding, Detection::UserSpecified)
    } else {
        use std::io::Read;
        let mut sample = Vec::new();
        File::open(path)?
            .take(DETECTION_SAMPLE as u64)
            .read_to_end(&mut sample)?;
        detect(&sample)
    };
    if encoding.is_plain_utf8() && forced.is_none() {
        return Ok((PieceTable::open_mapped(path)?, encoding, detection, false));
    }
    let bytes = fs::read(path)?;
    let (text, decode_errors) = encoding.decode(&bytes);
    Ok((
        PieceTable::from_bytes(text.into_bytes()),
        encoding,
        detection,
        decode_errors,
    ))
}

/// Dominant line ending in the head of the document.
fn detect_line_ending(table: &PieceTable) -> LineEnding {
    let sample = table.len().min(64 * 1024);
    let mut end = sample;
    while end > 0 {
        if let Ok(text) = table.text_range(0..end) {
            return LineEnding::detect(&text);
        }
        end -= 1;
    }
    LineEnding::Lf
}

#[cfg_attr(not(unix), allow(clippy::missing_const_for_fn))]
#[cfg_attr(not(unix), allow(clippy::unnecessary_wraps))]
fn sync_directory(directory: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(directory)?.sync_data()?;
    }
    #[cfg(not(unix))]
    {
        let _ = directory;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_document(_name: &str) -> (tempfile::TempDir, PathBuf) {
        let guard = tempfile::tempdir().unwrap();
        let directory = guard.path().to_path_buf();
        (guard, directory.join("note.txt"))
    }

    #[test]
    fn unsaved_edits_survive_reopen() {
        let (_temp_guard_105, path) = temp_document("recover");
        fs::write(&path, "hello").unwrap();
        {
            let mut document = Document::open(&path).unwrap();
            document.insert(5, " world").unwrap();
            // Dropped without saving: the journal must carry the edit.
        }
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.recovery().transactions, 1);
        assert_eq!(document.table().text().unwrap(), "hello world");
        assert!(document.is_dirty());
        assert!(document.has_journaled_edits());
        document.save().unwrap();
        assert!(!document.is_dirty());
        assert!(!document.has_journaled_edits());
        assert_eq!(document.recovery().transactions, 0);
        drop(document);
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.recovery().transactions, 0);
        assert_eq!(document.table().text().unwrap(), "hello world");
    }

    #[test]
    fn utf16_file_opens_edits_and_saves_as_utf16() {
        let (_temp_guard_106, path) = temp_document("utf16");
        fs::write(&path, TextEncoding::Utf16Le.encode("chào").unwrap()).unwrap();
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.encoding(), TextEncoding::Utf16Le);
        assert_eq!(document.detection(), Detection::ByteOrderMark);
        assert_eq!(document.table().text().unwrap(), "chào");
        let end = document.len();
        document.insert(end, "!").unwrap();
        document.save().unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(TextEncoding::Utf16Le.decode(&bytes).0, "chào!");
    }

    #[test]
    fn legacy_bytes_fall_back_and_reopen_reinterprets() {
        let (_temp_guard_107, path) = temp_document("legacy");
        // "tiếng" in Windows-1258 is not valid UTF-8.
        let bytes = TextEncoding::Windows1258.encode("tiếng Việt").unwrap();
        fs::write(&path, &bytes).unwrap();
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.detection(), Detection::Heuristic);
        document
            .reopen_with_encoding(TextEncoding::Windows1258)
            .unwrap();
        assert_eq!(document.table().text().unwrap(), "tiếng Việt");
        assert!(!document.is_dirty());
    }

    #[test]
    fn convert_encoding_and_line_ending_on_save() {
        let (_temp_guard_108, path) = temp_document("convert");
        fs::write(&path, "one\ntwo\n").unwrap();
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.line_ending(), LineEnding::Lf);
        document.set_encoding(TextEncoding::Utf8Bom);
        document.set_line_ending(LineEnding::CrLf);
        assert!(document.is_dirty());
        /* Conversions dirty without journaling anything. */
        assert!(!document.has_journaled_edits());
        document.save().unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"\xef\xbb\xbfone\r\ntwo\r\n".to_vec()
        );
    }

    #[test]
    fn replace_all_is_one_undo_step() {
        let (_temp_guard_109, path) = temp_document("replace");
        fs::write(&path, "cat cat cat").unwrap();
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.replace_all("cat", "dog").unwrap(), 3);
        assert_eq!(document.table().text().unwrap(), "dog dog dog");
        assert!(document.undo().unwrap());
        assert_eq!(document.table().text().unwrap(), "cat cat cat");
    }

    #[test]
    fn undo_is_journaled_and_recovered() {
        let (_temp_guard_110, path) = temp_document("undo");
        fs::write(&path, "abc").unwrap();
        {
            let mut document = Document::open(&path).unwrap();
            document.insert(3, "d").unwrap();
            assert!(document.undo().unwrap());
        }
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.table().text().unwrap(), "abc");
    }

    #[test]
    fn untitled_document_saves_as_and_starts_journaling() {
        let (_temp_guard_111, path) = temp_document("untitled");
        let mut document = Document::untitled();
        assert!(document.is_untitled());
        assert_eq!(document.path(), None);
        assert!(!document.is_dirty());
        document.insert(0, "draft").unwrap();
        assert!(document.is_dirty());
        assert!(matches!(document.save(), Err(Error::NoPath)));
        document.save_as(&path).unwrap();
        assert_eq!(document.path(), Some(path.as_path()));
        assert!(!document.is_dirty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "draft");
        // Edits after save-as journal against the new path.
        document.insert(5, "!").unwrap();
        drop(document);
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.recovery().transactions, 1);
        assert_eq!(document.table().text().unwrap(), "draft!");
    }

    #[test]
    fn save_as_clears_old_and_stale_target_journals() {
        let (_temp_guard_112, source) = temp_document("save-as-source");
        let target = source.with_file_name("target.txt");
        fs::write(&source, "one").unwrap();
        fs::write(&target, "old").unwrap();
        {
            // A stale journal at the target from an earlier session.
            let mut stale = Document::open(&target).unwrap();
            stale.insert(3, " stale").unwrap();
        }
        let mut document = Document::open(&source).unwrap();
        document.insert(3, " two").unwrap();
        document.save_as(&target).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "one two");
        drop(document);
        // Neither file recovers edits that save-as settled.
        let mut reopened_target = Document::open(&target).unwrap();
        assert_eq!(reopened_target.recovery().transactions, 0);
        assert_eq!(reopened_target.table().text().unwrap(), "one two");
        let mut reopened_source = Document::open(&source).unwrap();
        assert_eq!(reopened_source.recovery().transactions, 0);
        assert_eq!(reopened_source.table().text().unwrap(), "one");
    }

    #[test]
    fn tail_poll_folds_appends_and_rejects_rewrites() {
        use std::io::Write as _;
        let (_temp_guard_113, path) = temp_document("tail");
        fs::write(&path, "one\ntwo\n").unwrap();
        let mut document = Document::open(&path).unwrap();
        assert_eq!(
            document.poll_external_append().unwrap(),
            TailPoll::Unchanged
        );
        let mut append = OpenOptions::new().append(true).open(&path).unwrap();
        append.write_all(b"three\nfour").unwrap();
        drop(append);
        assert_eq!(
            document.poll_external_append().unwrap(),
            TailPoll::Appended {
                bytes: 10,
                lines: 1
            }
        );
        assert_eq!(document.table().text().unwrap(), "one\ntwo\nthree\nfour");
        assert!(!document.is_dirty());
        /* Partial UTF-8 waits for the next poll. */
        let mut append = OpenOptions::new().append(true).open(&path).unwrap();
        append.write_all(&[0xc3]).unwrap();
        drop(append);
        assert_eq!(
            document.poll_external_append().unwrap(),
            TailPoll::Unchanged
        );
        let mut append = OpenOptions::new().append(true).open(&path).unwrap();
        append.write_all(&[0xa9, b'\n']).unwrap();
        drop(append);
        assert!(matches!(
            document.poll_external_append().unwrap(),
            TailPoll::Appended { .. }
        ));
        assert_eq!(document.table().line_text(3).unwrap().unwrap(), "fouré");
        /* A rewrite is not an append. Replaced by rename,
         * as editors save: truncating in place is refused
         * on Windows while the file is memory-mapped. */
        let replacement = path.with_file_name("replacement.txt");
        fs::write(&replacement, "replaced entirely, longer than before\n").unwrap();
        fs::rename(&replacement, &path).unwrap();
        assert_eq!(document.poll_external_append().unwrap(), TailPoll::Changed);
        /* Unsaved edits block following. */
        document.insert(0, "x").unwrap();
        assert_eq!(document.poll_external_append().unwrap(), TailPoll::Changed);
    }

    #[test]
    fn discard_journal_drops_unsaved_recovery() {
        let (_temp_guard_114, path) = temp_document("discard");
        fs::write(&path, "kept").unwrap();
        {
            let mut document = Document::open(&path).unwrap();
            document.insert(4, " dropped").unwrap();
            document.discard_journal().unwrap();
        }
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.recovery().transactions, 0);
        assert_eq!(document.table().text().unwrap(), "kept");
        assert!(!document.is_dirty());
    }
}
