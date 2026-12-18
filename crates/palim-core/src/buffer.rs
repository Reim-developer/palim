use std::fs::File;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

#[cfg(unix)]
use memmap2::Advice;
use memmap2::Mmap;

use crate::error::{Error, Result};
use crate::source::{ByteSource, Original};

/// One primitive edit. A delete carries the removed text so the edit is
/// invertible and can be journaled for undo after recovery.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Edit {
    /// Insert `text` at byte `position`.
    Insert {
        /// Byte position of the insertion.
        position: usize,
        /// Inserted text.
        text: String,
    },
    /// Delete `text` starting at byte `position`.
    Delete {
        /// Byte position of the deletion.
        position: usize,
        /// Deleted text.
        text: String,
    },
}

impl Edit {
    /// The inverse edit, which undoes this edit.
    #[must_use]
    pub fn inverse(&self) -> Self {
        match self {
            Self::Insert { position, text } => Self::Delete {
                position: *position,
                text: text.clone(),
            },
            Self::Delete { position, text } => Self::Insert {
                position: *position,
                text: text.clone(),
            },
        }
    }

    /// Byte position at which the edit applies.
    #[must_use]
    pub const fn position(&self) -> usize {
        match self {
            Self::Insert { position, .. } | Self::Delete { position, .. } => *position,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Source {
    Original,
    Add,
}

#[derive(Clone, Copy, Debug)]
struct Piece {
    source: Source,
    start: usize,
    length: usize,
}

/// Bytes between sparse line-index checkpoints. A checkpoint is a
/// (line, byte offset) pair at a line start; locating a line scans
/// at most roughly this many bytes from the nearest checkpoint, so
/// index memory is O(bytes / `CHECKPOINT_BYTES`), not O(lines).
const CHECKPOINT_BYTES: usize = 64 * 1024;

struct LineIndex {
    checkpoints: Vec<(usize, usize)>,
    lines: usize,
}

/// Full-document scans run in chunks this large, releasing
/// each chunk's mapped pages before moving on, so peak RSS
/// during a scan is bounded by the chunk, not the file.
const SCAN_CHUNK_BYTES: usize = 8 * 1024 * 1024;

/// A piece-table text buffer.
///
/// The original content is held once (memory-mapped when it comes from a
/// file) and never copied on edit; inserted text accumulates in an add
/// buffer, and the document is a list of pieces referencing the two.
/// Edits therefore cost O(pieces), independent of document size, and the
/// original bytes remain available for undo.
pub struct PieceTable {
    /* Shared so a snapshot (validation, review) can hold the
     * document without copying it. The add buffer is shared
     * copy-on-write: the first insert into either table after
     * a snapshot copies it, and only then. */
    original: Arc<Original>,
    add: Arc<Vec<u8>>,
    pieces: Vec<Piece>,
    length: usize,
    undo_stack: Vec<Vec<Edit>>,
    redo_stack: Vec<Vec<Edit>>,
    open_transaction: Option<Vec<Edit>>,
    line_index: Option<LineIndex>,
}

/// Newlines in `from..to` over a piece list, without borrowing
/// the table, so streaming match callbacks can count lines.
fn count_newlines_in(
    pieces: &[Piece],
    original: &Original,
    add: &[u8],
    from: usize,
    to: usize,
) -> usize {
    let mut count = 0_usize;
    let mut offset = 0_usize;
    for piece in pieces {
        let piece_end = offset + piece.length;
        if piece_end > from && offset < to {
            let slice = match piece.source {
                Source::Original => original.as_slice(),
                Source::Add => add,
            };
            let start = from.saturating_sub(offset);
            let end = (to - offset).min(piece.length);
            count +=
                memchr::memchr_iter(b'\n', &slice[piece.start + start..piece.start + end]).count();
        }
        offset = piece_end;
        if offset >= to {
            break;
        }
    }
    count
}

impl PieceTable {
    /// Creates a buffer holding `text`.
    #[must_use]
    pub fn from_text(text: &str) -> Self {
        Self::from_bytes(text.as_bytes().to_vec())
    }

    /// Creates a buffer holding owned `bytes`, assumed to be UTF-8 text.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let length = bytes.len();
        let pieces = if length == 0 {
            Vec::new()
        } else {
            vec![Piece {
                source: Source::Original,
                start: 0,
                length,
            }]
        };
        Self {
            original: Arc::new(Original::Owned(bytes)),
            add: Arc::new(Vec::new()),
            pieces,
            length,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open_transaction: None,
            line_index: None,
        }
    }

    /// Opens `path` by memory-mapping it, without reading it into memory.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be opened or mapped.
    ///
    /// # Safety note
    ///
    /// If another process truncates the file while it is mapped, reading
    /// the mapping can fault. Callers that cannot exclude external
    /// truncation should copy the file first.
    pub fn open_mapped(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        if metadata.len() == 0 {
            return Ok(Self::from_bytes(Vec::new()));
        }
        // SAFETY: the mapping is read-only and the file is not truncated
        // by this process; external truncation is documented above.
        let map = unsafe { Mmap::map(&file)? };
        /* The editor reads windows, not the whole file: stop the
         * kernel readahead from faulting a huge log into RAM.
         * Advice is a Unix madvise concept; other platforms have
         * no equivalent call here. */
        #[cfg(unix)]
        let _ = map.advise(Advice::Random);
        let length = map.len();
        Ok(Self {
            original: Arc::new(Original::Mapped(map)),
            add: Arc::new(Vec::new()),
            pieces: vec![Piece {
                source: Source::Original,
                start: 0,
                length,
            }],
            length,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open_transaction: None,
            line_index: None,
        })
    }

    /// Document length in bytes.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.length
    }

    /// Whether the document is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Number of pieces; grows with edits, not with document size.
    #[must_use]
    pub const fn piece_count(&self) -> usize {
        self.pieces.len()
    }

    /// An independent table holding the same text, sharing the
    /// original and add buffers with this one. Only the piece
    /// list is copied, so snapshotting a huge document is
    /// cheap; the snapshot carries no undo history. Later
    /// edits to either table do not affect the other: the
    /// first insert into a table whose add buffer is shared
    /// with a snapshot copies that buffer first. This is the
    /// shape for validating or hashing a document without
    /// holding whatever lock guards the live table.
    #[must_use]
    pub fn snapshot(&self) -> Self {
        Self {
            original: Arc::clone(&self.original),
            add: Arc::clone(&self.add),
            pieces: self.pieces.clone(),
            length: self.length,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open_transaction: None,
            line_index: None,
        }
    }

    /// Visits the piece slices overlapping byte `range`
    /// (clamped to the document) as (document offset, bytes),
    /// in order, without copying.
    fn for_each_range_slice(&self, range: Range<usize>, mut visit: impl FnMut(usize, &[u8])) {
        let start = range.start.min(self.length);
        let end = range.end.min(self.length);
        if start >= end {
            return;
        }
        let mut offset = 0_usize;
        for piece in &self.pieces {
            let piece_end = offset + piece.length;
            if piece_end > start && offset < end {
                let from = start.saturating_sub(offset);
                let to = (end - offset).min(piece.length);
                let slice = self.source_slice(piece.source);
                visit(offset + from, &slice[piece.start + from..piece.start + to]);
            }
            offset = piece_end;
            if offset >= end {
                break;
            }
        }
    }

    /// Newlines in byte `range`, clamped to the document.
    /// Scans pieces in place without copying, so counting
    /// lines between two ascending offsets costs one pass
    /// over the span between them, however long its lines are.
    #[must_use]
    pub fn newlines_in(&self, range: Range<usize>) -> usize {
        let mut count = 0_usize;
        self.for_each_range_slice(range, |_, bytes| {
            count += memchr::memchr_iter(b'\n', bytes).count();
        });
        count
    }

    /// Absolute offset of the last newline in byte `range`,
    /// clamped to the document, scanning pieces in place.
    #[must_use]
    pub fn last_newline_in(&self, range: Range<usize>) -> Option<usize> {
        let mut found = None;
        self.for_each_range_slice(range, |offset, bytes| {
            if let Some(at) = memchr::memrchr(b'\n', bytes) {
                found = Some(offset + at);
            }
        });
        found
    }

    /// Characters in byte `range`, clamped to the document,
    /// counted as UTF-8 leading bytes in place without
    /// copying. For valid UTF-8 text (what a document holds)
    /// this is the character count; a range starting or
    /// ending mid-character counts the partial character at
    /// its leading byte when that byte is inside the range.
    #[must_use]
    pub fn char_count_in(&self, range: Range<usize>) -> usize {
        let mut count = 0_usize;
        self.for_each_range_slice(range, |_, bytes| {
            count += bytes
                .iter()
                .filter(|byte| !(0x80_u8..0xc0_u8).contains(byte))
                .count();
        });
        count
    }

    fn source_slice(&self, source: Source) -> &[u8] {
        match source {
            Source::Original => self.original.as_slice(),
            Source::Add => &self.add,
        }
    }

    /// Visits the document in scan chunks, in order, as
    /// (document offset, bytes). Pieces split at
    /// `SCAN_CHUNK_BYTES` and each original chunk's mapped
    /// pages release after the visit, so a full-document scan
    /// holds at most one chunk resident on a huge log.
    fn for_each_chunk(&self, mut visit: impl FnMut(usize, &[u8])) {
        let mut offset = 0_usize;
        for piece in &self.pieces {
            let mut done = 0_usize;
            while done < piece.length {
                let take = SCAN_CHUNK_BYTES.min(piece.length - done);
                {
                    let slice = self.source_slice(piece.source);
                    visit(
                        offset + done,
                        &slice[piece.start + done..piece.start + done + take],
                    );
                }
                if piece.source == Source::Original {
                    self.original.release_range(piece.start + done, take);
                }
                done += take;
            }
            offset += piece.length;
        }
    }

    fn byte_at(&self, position: usize) -> Option<u8> {
        let mut offset = 0;
        for piece in &self.pieces {
            if position < offset + piece.length {
                let index = piece.start + (position - offset);
                return self.source_slice(piece.source).get(index).copied();
            }
            offset += piece.length;
        }
        None
    }

    fn check_boundary(&self, position: usize) -> Result<()> {
        if position > self.length {
            return Err(Error::InvalidPosition {
                position,
                length: self.length,
            });
        }
        if let Some(byte) = self.byte_at(position) {
            if (0x80..0xc0).contains(&byte) {
                return Err(Error::NotCharBoundary { position });
            }
        }
        Ok(())
    }

    /// Inserts `text` at byte `position` and returns the recorded edit.
    ///
    /// # Errors
    ///
    /// Returns an error if `position` is outside the document or splits
    /// a UTF-8 character.
    pub fn insert(&mut self, position: usize, text: &str) -> Result<Edit> {
        self.check_boundary(position)?;
        let edit = Edit::Insert {
            position,
            text: text.to_owned(),
        };
        self.apply(&edit);
        self.record(edit.clone());
        Ok(edit)
    }

    /// Deletes the byte `range` and returns the recorded edit.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is invalid, splits a UTF-8
    /// character, or the deleted bytes are not valid UTF-8.
    pub fn delete(&mut self, range: Range<usize>) -> Result<Edit> {
        let edit = self.prepare_delete(range)?;
        self.apply(&edit);
        self.record(edit.clone());
        Ok(edit)
    }

    /// Builds the delete edit for `range` without applying it, so a
    /// caller can journal the edit before it takes effect.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is invalid or splits a character.
    pub fn prepare_delete(&self, range: Range<usize>) -> Result<Edit> {
        if range.start > range.end || range.end > self.len() {
            return Err(Error::InvalidRange {
                start: range.start,
                end: range.end,
                length: self.length,
            });
        }
        self.check_boundary(range.start)?;
        self.check_boundary(range.end)?;
        Ok(Edit::Delete {
            position: range.start,
            text: self.text_range(range)?,
        })
    }

    /// Validates an insert without applying it.
    ///
    /// # Errors
    ///
    /// Returns an error if `position` is invalid or splits a character.
    pub fn prepare_insert(&self, position: usize, text: &str) -> Result<Edit> {
        self.check_boundary(position)?;
        Ok(Edit::Insert {
            position,
            text: text.to_owned(),
        })
    }

    /// Applies a previously prepared edit and records it for undo.
    pub fn apply_recorded(&mut self, edit: &Edit) {
        self.apply(edit);
        self.record(edit.clone());
    }

    /// Applies a transaction of prepared edits as one undo step.
    pub fn apply_transaction(&mut self, edits: &[Edit]) {
        for edit in edits {
            self.apply(edit);
        }
        if !edits.is_empty() {
            self.redo_stack.clear();
            match &mut self.open_transaction {
                Some(open) => open.extend(edits.iter().cloned()),
                None => self.undo_stack.push(edits.to_vec()),
            }
        }
    }

    /// Whether `edits` apply cleanly to the current text:
    /// positions in range and on character boundaries, and every
    /// delete removing exactly its recorded text. Journal
    /// recovery validates before applying, so a journal written
    /// against different content cannot corrupt the document.
    #[must_use]
    pub fn validate_transaction(&self, edits: &[Edit]) -> bool {
        /* Simulate on a snapshot: positions shift as edits
         * apply sequentially, and a scratch copy of a huge
         * document would double its RAM during journal
         * recovery. The snapshot shares both buffers and
         * copies only the piece list. */
        let mut scratch = self.snapshot();
        for edit in edits {
            match edit {
                Edit::Insert { position, .. } => {
                    if scratch.check_boundary(*position).is_err() {
                        return false;
                    }
                }
                Edit::Delete { position, text } => {
                    let end = position.saturating_add(text.len());
                    if end > scratch.length
                        || scratch
                            .bytes_range(*position..end)
                            .map_or(true, |bytes| bytes != text.as_bytes())
                    {
                        return false;
                    }
                }
            }
            scratch.apply(edit);
        }
        true
    }

    fn record(&mut self, edit: Edit) {
        self.redo_stack.clear();
        match &mut self.open_transaction {
            Some(open) => open.push(edit),
            None => self.undo_stack.push(vec![edit]),
        }
    }

    /// Begins grouping subsequent edits into one undo step. Beginning a
    /// transaction while one is open is a no-op.
    pub fn begin_transaction(&mut self) {
        if self.open_transaction.is_none() {
            self.open_transaction = Some(Vec::new());
        }
    }

    /// Ends the open transaction, if any.
    pub fn commit_transaction(&mut self) {
        if let Some(edits) = self.open_transaction.take() {
            if !edits.is_empty() {
                self.undo_stack.push(edits);
            }
        }
    }

    /// The effective edits an undo would apply, in application order,
    /// without applying them. Used to journal an undo before it happens.
    #[must_use]
    pub fn peek_undo(&self) -> Vec<Edit> {
        self.undo_stack
            .last()
            .map(|edits| edits.iter().rev().map(Edit::inverse).collect())
            .unwrap_or_default()
    }

    /// The effective edits a redo would apply, in application order.
    #[must_use]
    pub fn peek_redo(&self) -> Vec<Edit> {
        self.redo_stack.last().cloned().unwrap_or_default()
    }

    /// Undoes the most recent transaction. Returns whether anything was
    /// undone.
    pub fn undo(&mut self) -> bool {
        let Some(edits) = self.undo_stack.pop() else {
            return false;
        };
        for edit in edits.iter().rev() {
            self.apply(&edit.inverse());
        }
        self.redo_stack.push(edits);
        true
    }

    /// Redoes the most recently undone transaction.
    pub fn redo(&mut self) -> bool {
        let Some(edits) = self.redo_stack.pop() else {
            return false;
        };
        for edit in &edits {
            self.apply(edit);
        }
        self.undo_stack.push(edits);
        true
    }

    /// Whether an undo step is available.
    #[must_use]
    pub const fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Whether a redo step is available.
    #[must_use]
    pub const fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Number of undo steps currently available.
    #[must_use]
    pub const fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of redo steps currently available.
    #[must_use]
    pub const fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    fn apply(&mut self, edit: &Edit) {
        self.update_line_index(edit);
        match edit {
            Edit::Insert { position, text } => self.apply_insert(*position, text),
            Edit::Delete { position, text } => {
                self.apply_delete(*position, text.len());
            }
        }
    }

    /// Keeps a built line index valid across an edit without
    /// rescanning the document: checkpoints past the edit shift by
    /// the edit's byte and line delta, checkpoints inside a deleted
    /// range drop, and a large insertion gains its own checkpoints.
    /// This is what makes tail appends and edits in a huge log
    /// O(edit), not O(file).
    fn update_line_index(&mut self, edit: &Edit) {
        if self.line_index.is_none() {
            return;
        }
        match edit {
            Edit::Insert { position, text } => {
                let added_lines = memchr::memchr_iter(b'\n', text.as_bytes()).count();
                let base_line = self.line_at_offset(*position);
                let index = self.line_index.as_mut().expect("checked above");
                for (line, offset) in &mut index.checkpoints {
                    if *offset > *position {
                        *offset += text.len();
                        *line += added_lines;
                    }
                }
                index.lines += added_lines;
                if text.len() >= CHECKPOINT_BYTES {
                    let mut line = base_line;
                    let mut last = *position;
                    for at in memchr::memchr_iter(b'\n', text.as_bytes()) {
                        line += 1;
                        let start = position + at + 1;
                        if start - last >= CHECKPOINT_BYTES {
                            index.checkpoints.push((line, start));
                            last = start;
                        }
                    }
                    index.checkpoints.sort_unstable();
                    index.checkpoints.dedup();
                }
            }
            Edit::Delete { position, text } => {
                let removed_lines = memchr::memchr_iter(b'\n', text.as_bytes()).count();
                let end = position + text.len();
                let index = self.line_index.as_mut().expect("checked above");
                index
                    .checkpoints
                    .retain(|(_, offset)| *offset <= *position || *offset >= end);
                for (line, offset) in &mut index.checkpoints {
                    if *offset >= end && *offset > *position {
                        *offset -= text.len();
                        *line -= removed_lines;
                    }
                }
                index.lines -= removed_lines;
                index.checkpoints.dedup();
            }
        }
    }

    /// Appends text that arrived from outside the editor (a log
    /// file growing on disk). Not recorded for undo: it is not the
    /// user's edit.
    pub fn append_external(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let position = self.length;
        self.update_line_index(&Edit::Insert {
            position,
            text: text.to_owned(),
        });
        self.apply_insert(position, text);
    }

    fn apply_insert(&mut self, position: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        let add_start = self.add.len();
        Arc::make_mut(&mut self.add).extend_from_slice(text.as_bytes());
        let piece = Piece {
            source: Source::Add,
            start: add_start,
            length: text.len(),
        };
        let index = self.split_at(position);
        self.pieces.insert(index, piece);
        self.length += text.len();
    }

    fn apply_delete(&mut self, position: usize, count: usize) {
        if count == 0 {
            return;
        }
        let start_index = self.split_at(position);
        let end_index = self.split_at(position + count);
        self.pieces.drain(start_index..end_index);
        self.length -= count;
    }

    /// Splits the piece containing `position` so a piece boundary exists
    /// there, and returns the index of the piece starting at `position`.
    fn split_at(&mut self, position: usize) -> usize {
        if position == self.length {
            return self.pieces.len();
        }
        let mut offset = 0;
        for index in 0..self.pieces.len() {
            let piece = self.pieces[index];
            if position == offset {
                return index;
            }
            if position < offset + piece.length {
                let left_length = position - offset;
                let left = Piece {
                    length: left_length,
                    ..piece
                };
                let right = Piece {
                    start: piece.start + left_length,
                    length: piece.length - left_length,
                    ..piece
                };
                self.pieces[index] = left;
                self.pieces.insert(index + 1, right);
                return index + 1;
            }
            offset += piece.length;
        }
        self.pieces.len()
    }

    /// Copies the byte `range` out of the document.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is invalid.
    pub fn bytes_range(&self, range: Range<usize>) -> Result<Vec<u8>> {
        if range.start > range.end || range.end > self.len() {
            return Err(Error::InvalidRange {
                start: range.start,
                end: range.end,
                length: self.length,
            });
        }
        let mut out = Vec::with_capacity(range.end - range.start);
        let mut offset = 0;
        for piece in &self.pieces {
            let piece_end = offset + piece.length;
            if piece_end > range.start && offset < range.end {
                let from = range.start.saturating_sub(offset);
                let to = (range.end - offset).min(piece.length);
                let slice = self.source_slice(piece.source);
                out.extend_from_slice(&slice[piece.start + from..piece.start + to]);
            }
            offset = piece_end;
            if offset >= range.end {
                break;
            }
        }
        Ok(out)
    }

    /// The text in byte `range`.
    ///
    /// # Errors
    ///
    /// Returns an error if the range is invalid or not valid UTF-8.
    pub fn text_range(&self, range: Range<usize>) -> Result<String> {
        String::from_utf8(self.bytes_range(range)?).map_err(|_| Error::InvalidUtf8)
    }

    /// The whole document as text. For huge documents prefer
    /// [`PieceTable::text_range`] or line windows.
    ///
    /// # Errors
    ///
    /// Returns an error if the document is not valid UTF-8.
    pub fn text(&self) -> Result<String> {
        self.text_range(0..self.length)
    }

    /// Streams the document bytes to `writer` piece by piece, without
    /// materializing it.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if writing fails.
    pub fn write_to<W: std::io::Write>(&self, writer: &mut W) -> Result<()> {
        for piece in &self.pieces {
            let slice = self.source_slice(piece.source);
            writer.write_all(&slice[piece.start..piece.start + piece.length])?;
        }
        Ok(())
    }

    fn ensure_line_index(&mut self) {
        if self.line_index.is_some() {
            return;
        }
        let mut checkpoints = vec![(0, 0)];
        let mut lines = 1_usize;
        let mut last_checkpoint = 0_usize;
        self.for_each_chunk(|offset, bytes| {
            for at in memchr::memchr_iter(b'\n', bytes) {
                lines += 1;
                let start = offset + at + 1;
                if start - last_checkpoint >= CHECKPOINT_BYTES {
                    checkpoints.push((lines - 1, start));
                    last_checkpoint = start;
                }
            }
        });
        self.line_index = Some(LineIndex { checkpoints, lines });
    }

    /// Number of sparse line-index checkpoints, building the index
    /// first. Exposed so callers and benchmarks can verify index
    /// memory stays proportional to bytes, not lines.
    pub fn line_index_checkpoints(&mut self) -> usize {
        self.ensure_line_index();
        self.line_index
            .as_ref()
            .map_or(0, |index| index.checkpoints.len())
    }

    /// Number of lines. An empty document is one empty line, and a
    /// trailing newline adds a final empty line. The first call
    /// builds the sparse index with a SIMD newline scan; later
    /// calls are O(1), including after edits and tail appends.
    pub fn line_count(&mut self) -> usize {
        self.ensure_line_index();
        self.line_index.as_ref().map_or(1, |index| index.lines)
    }

    /// Offset just past the `count`-th newline at or after `from`,
    /// scanning pieces in place. `None` when fewer remain.
    fn after_newlines(&self, from: usize, count: usize) -> Option<usize> {
        if count == 0 {
            return Some(from);
        }
        let mut remaining = count;
        let mut offset = 0_usize;
        for piece in &self.pieces {
            let piece_end = offset + piece.length;
            if piece_end > from {
                let slice = self.source_slice(piece.source);
                let skip = from.saturating_sub(offset);
                let bytes = &slice[piece.start + skip..piece.start + piece.length];
                for at in memchr::memchr_iter(b'\n', bytes) {
                    remaining -= 1;
                    if remaining == 0 {
                        return Some(offset + skip + at + 1);
                    }
                }
            }
            offset = piece_end;
        }
        None
    }

    /// Newlines in the byte range `from..to`.
    fn count_newlines(&self, from: usize, to: usize) -> usize {
        count_newlines_in(&self.pieces, &self.original, &self.add, from, to)
    }

    /// Zero-based line containing byte `offset`.
    pub fn line_at_offset(&mut self, offset: usize) -> usize {
        self.ensure_line_index();
        let Some(index) = self.line_index.as_ref() else {
            return 0;
        };
        let at = index
            .checkpoints
            .partition_point(|(_, start)| *start <= offset);
        let (line, start) = index.checkpoints[at.saturating_sub(1)];
        line + self.count_newlines(start, offset.min(self.length))
    }

    /// Byte range of zero-based `line`, excluding the newline.
    pub fn line_range(&mut self, line: usize) -> Option<Range<usize>> {
        self.ensure_line_index();
        let index = self.line_index.as_ref()?;
        if line >= index.lines {
            return None;
        }
        let at = index
            .checkpoints
            .partition_point(|(checkpoint_line, _)| *checkpoint_line <= line);
        let (checkpoint_line, checkpoint_offset) = index.checkpoints[at.saturating_sub(1)];
        let start = self.after_newlines(checkpoint_offset, line - checkpoint_line)?;
        let end = self
            .after_newlines(start, 1)
            .map_or(self.length, |next| next - 1);
        Some(start..end)
    }

    /// Text of zero-based `line`, without the newline.
    ///
    /// # Errors
    ///
    /// Returns an error if the line is not valid UTF-8.
    pub fn line_text(&mut self, line: usize) -> Result<Option<String>> {
        match self.line_range(line) {
            Some(range) => Ok(Some(self.text_range(range)?)),
            None => Ok(None),
        }
    }

    /// Texts of `count` lines starting at zero-based `start`, in
    /// one sequential pass: the virtual-scroll window fetch.
    /// Fewer than `count` lines come back at the document end.
    ///
    /// # Errors
    ///
    /// Returns an error if a line is not valid UTF-8.
    pub fn lines_text(&mut self, start: usize, count: usize) -> Result<Vec<String>> {
        let total = self.line_count();
        let mut lines = Vec::with_capacity(count.min(total.saturating_sub(start)));
        let Some(mut range) = self.line_range(start) else {
            return Ok(lines);
        };
        for _ in 0..count {
            lines.push(self.text_range(range.clone())?);
            if range.end >= self.length {
                break;
            }
            let next_start = range.end + 1;
            let next_end = self
                .after_newlines(next_start, 1)
                .map_or(self.length, |next| next - 1);
            range = next_start..next_end;
            if lines.len() >= total - start {
                break;
            }
        }
        Ok(lines)
    }

    /// Byte offset of the start of zero-based `line`.
    pub fn line_start(&mut self, line: usize) -> Option<usize> {
        self.line_range(line).map(|range| range.start)
    }

    /// Finds every non-overlapping occurrence of `needle`, as byte
    /// positions. Each piece is searched in place with `memmem`
    /// (SIMD); only the `needle.len() - 1` byte carry across a
    /// piece boundary is ever copied, so searching a memory-mapped
    /// log does not allocate a copy of the file.
    #[must_use]
    pub fn find_all(&self, needle: &str) -> Vec<usize> {
        let mut found = Vec::new();
        self.for_each_match(needle, |position| found.push(position));
        found
    }

    /// Streams every non-overlapping occurrence of `needle` to
    /// `visit` without collecting positions: a broad filter
    /// over millions of matches holds only its line index.
    fn for_each_match(&self, needle: &str, mut visit: impl FnMut(usize)) {
        if needle.is_empty() || needle.len() > self.length {
            return;
        }
        let finder = memchr::memmem::Finder::new(needle.as_bytes());
        let mut carry: Vec<u8> = Vec::new();
        let mut carry_start = 0_usize;
        let mut next_allowed = 0_usize;
        /* Segments are pieces split into scan chunks, so mapped
         * pages release chunk by chunk and peak RSS stays
         * bounded on a huge log. The carry logic treats every
         * segment boundary the same. */
        self.for_each_chunk(|offset, bytes| {
            if !carry.is_empty() {
                /* Matches spanning the boundary start in
                 * the carry and end inside this head. */
                let head = (needle.len() - 1).min(bytes.len());
                let mut window = Vec::with_capacity(carry.len() + head);
                window.extend_from_slice(&carry);
                window.extend_from_slice(&bytes[..head]);
                for at in finder.find_iter(&window) {
                    let position = carry_start + at;
                    if position >= next_allowed && position < offset {
                        visit(position);
                        next_allowed = position + needle.len();
                    }
                }
            }
            for at in finder.find_iter(bytes) {
                let position = offset + at;
                if position >= next_allowed {
                    visit(position);
                    next_allowed = position + needle.len();
                }
            }
            let keep = (needle.len() - 1).min(carry.len() + bytes.len());
            if keep > 0 {
                let mut tail = Vec::with_capacity(keep);
                if bytes.len() >= keep {
                    tail.extend_from_slice(&bytes[bytes.len() - keep..]);
                } else {
                    tail.extend_from_slice(&carry[carry.len() - (keep - bytes.len())..]);
                    tail.extend_from_slice(bytes);
                }
                carry_start = offset + bytes.len() - keep;
                carry = tail;
            }
        });
    }

    /// Zero-based numbers of lines containing `needle`, ascending,
    /// each line once: the log-filter index. Matches stream in
    /// and newlines count incrementally between consecutive
    /// matches, so the whole filter is one pass holding only
    /// the index itself, at four bytes per matching line.
    pub fn matching_lines(&mut self, needle: &str) -> Vec<u32> {
        let mut lines: Vec<u32> = Vec::new();
        let mut cursor = 0_usize;
        let mut line = 0_usize;
        let pieces = &self.pieces;
        let original = &self.original;
        let add: &[u8] = &self.add;
        self.for_each_match(needle, |position| {
            line += count_newlines_in(pieces, original, add, cursor, position);
            cursor = position;
            let line32 = u32::try_from(line).unwrap_or(u32::MAX);
            if lines.last() != Some(&line32) {
                lines.push(line32);
            }
        });
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_delete_undo_redo() {
        let mut table = PieceTable::from_text("hello world");
        table.insert(5, ",").unwrap();
        table.delete(0..1).unwrap();
        assert_eq!(table.text().unwrap(), "ello, world");
        assert_eq!(table.undo_depth(), 2);
        assert_eq!(table.redo_depth(), 0);
        assert!(table.undo());
        assert!(table.undo());
        assert_eq!(table.text().unwrap(), "hello world");
        assert_eq!(table.undo_depth(), 0);
        assert_eq!(table.redo_depth(), 2);
        assert!(table.redo());
        assert_eq!(table.text().unwrap(), "hello, world");
    }

    #[test]
    fn snapshot_is_independent_of_later_edits() {
        let mut table = PieceTable::from_text("hello");
        table.insert(5, " world").unwrap();
        let mut snapshot = table.snapshot();
        assert_eq!(snapshot.text().unwrap(), "hello world");
        assert!(!snapshot.can_undo());
        /* Editing either side after the snapshot must not
         * leak into the other, including through the shared
         * add buffer. */
        table.insert(0, "say ").unwrap();
        snapshot.insert(11, "!").unwrap();
        snapshot.delete(0..1).unwrap();
        assert_eq!(table.text().unwrap(), "say hello world");
        assert_eq!(snapshot.text().unwrap(), "ello world!");
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)] // The reversed range is the case under test.
    fn newlines_in_counts_a_clamped_range() {
        let mut table = PieceTable::from_text("a\nb\nc");
        table.insert(1, "x\ny").unwrap();
        assert_eq!(table.text().unwrap(), "ax\ny\nb\nc");
        assert_eq!(table.newlines_in(0..table.len()), 3);
        assert_eq!(table.newlines_in(2..5), 2);
        assert_eq!(table.newlines_in(5..2), 0);
        assert_eq!(table.newlines_in(0..usize::MAX), 3);
        assert_eq!(table.last_newline_in(0..table.len()), Some(6));
        assert_eq!(table.last_newline_in(0..5), Some(4));
        assert_eq!(table.last_newline_in(7..table.len()), None);
        assert_eq!(table.char_count_in(0..table.len()), 8);
        let unicode = PieceTable::from_text("aé b");
        assert_eq!(unicode.char_count_in(0..unicode.len()), 4);
        assert_eq!(unicode.char_count_in(1..3), 1);
    }

    #[test]
    fn transaction_is_one_undo_step() {
        let mut table = PieceTable::from_text("abc");
        table.begin_transaction();
        table.insert(3, "d").unwrap();
        table.insert(4, "e").unwrap();
        table.commit_transaction();
        assert!(table.undo());
        assert_eq!(table.text().unwrap(), "abc");
    }

    #[test]
    fn unicode_boundaries_are_enforced() {
        let mut table = PieceTable::from_text("aé b");
        assert!(table.insert(2, "x").is_err());
        table.insert(3, "x").unwrap();
        assert_eq!(table.text().unwrap(), "aéx b");
    }

    #[test]
    fn lines_and_search_span_pieces() {
        let mut table = PieceTable::from_text("one\ntwo\nthree");
        table.insert(3, "X").unwrap();
        assert_eq!(table.line_count(), 3);
        assert_eq!(table.line_text(1).unwrap().as_deref(), Some("two"));
        table.insert(5, "needle").unwrap();
        assert_eq!(table.find_all("needle"), vec![5]);
        assert_eq!(table.find_all("o"), vec![0, 13]);
    }

    #[test]
    fn new_edit_clears_the_redo_stack() {
        let mut table = PieceTable::from_text("abc");
        table.insert(3, "d").unwrap();
        assert!(table.undo());
        assert!(table.can_redo());
        table.insert(3, "x").unwrap();
        assert!(!table.can_redo());
        assert!(!table.redo());
        assert_eq!(table.text().unwrap(), "abcx");
    }

    #[test]
    fn out_of_range_edits_are_errors_and_change_nothing() {
        let mut table = PieceTable::from_text("abc");
        assert!(table.insert(4, "x").is_err());
        assert!(table.delete(2..4).is_err());
        let (start, end) = (2, 1);
        assert!(table.delete(start..end).is_err());
        assert_eq!(table.text().unwrap(), "abc");
        assert!(!table.can_undo());
    }

    #[test]
    fn find_all_is_non_overlapping_and_empty_needle_matches_nothing() {
        let table = PieceTable::from_text("aaaa");
        assert_eq!(table.find_all("aa"), vec![0, 2]);
        assert_eq!(table.find_all(""), Vec::<usize>::new());
        assert_eq!(table.find_all("aaaaa"), Vec::<usize>::new());
    }

    #[test]
    fn delete_everything_then_undo_and_write_to() {
        let mut table = PieceTable::from_text("hello");
        table.insert(5, " world").unwrap();
        let mut written = Vec::new();
        table.write_to(&mut written).unwrap();
        assert_eq!(written, b"hello world");
        table.delete(0..table.len()).unwrap();
        assert!(table.is_empty());
        assert_eq!(table.line_count(), 1);
        assert!(table.undo());
        assert_eq!(table.text().unwrap(), "hello world");
    }

    #[test]
    fn sparse_index_survives_edits_and_appends() {
        let mut text = String::new();
        for line in 0..20_000 {
            use std::fmt::Write as _;
            let _ = writeln!(text, "line {line} ERROR");
        }
        let mut table = PieceTable::from_text(&text);
        assert_eq!(table.line_count(), 20_001);
        /* Sparse: far fewer checkpoints than lines. */
        assert!(table.line_index_checkpoints() < 20);
        assert_eq!(
            table.line_text(19_999).unwrap().unwrap(),
            "line 19999 ERROR"
        );
        /* Edit near the start: index shifts, no rescan needed. */
        table.insert(0, "header\n").unwrap();
        assert_eq!(table.line_count(), 20_002);
        assert_eq!(table.line_text(1).unwrap().unwrap(), "line 0 ERROR");
        assert_eq!(
            table.line_text(20_000).unwrap().unwrap(),
            "line 19999 ERROR"
        );
        table.delete(0..7).unwrap();
        assert_eq!(table.line_count(), 20_001);
        /* Tail appends extend the index incrementally. */
        for index in 0..5_000 {
            table.append_external(&format!("tail {index}\n"));
        }
        assert_eq!(table.line_count(), 25_001);
        assert_eq!(table.line_text(24_999).unwrap().unwrap(), "tail 4999");
        assert!(!table.can_undo() || table.undo_depth() == 2);
        /* Window fetch and filter agree with the index. */
        assert_eq!(
            table.lines_text(19_998, 3).unwrap(),
            vec!["line 19998 ERROR", "line 19999 ERROR", "tail 0"]
        );
        let errors = table.matching_lines("ERROR");
        assert_eq!(errors.len(), 20_000);
        assert_eq!(errors[19_999], 19_999);
        assert_eq!(table.matching_lines("tail 4999"), vec![24_999]);
        assert_eq!(table.line_at_offset(0), 0);
    }

    #[test]
    fn find_spans_piece_boundaries() {
        let mut table = PieceTable::from_text("xxnee");
        table.insert(5, "dle yy needle").unwrap();
        assert_eq!(table.find_all("needle"), vec![2, 12]);
    }

    #[test]
    fn validate_transaction_simulates_sequential_edits() {
        let table = PieceTable::from_text("cat cat");
        let good = [
            Edit::Delete {
                position: 0,
                text: "cat".to_owned(),
            },
            Edit::Insert {
                position: 0,
                text: "dog".to_owned(),
            },
            Edit::Delete {
                position: 4,
                text: "cat".to_owned(),
            },
        ];
        assert!(table.validate_transaction(&good));
        let bad = [
            Edit::Insert {
                position: 0,
                text: "dog ".to_owned(),
            },
            Edit::Delete {
                position: 4,
                text: "dog".to_owned(),
            },
        ];
        assert!(!table.validate_transaction(&bad));
        assert_eq!(table.text().unwrap(), "cat cat");
    }

    #[test]
    fn peek_undo_reports_without_applying() {
        let mut table = PieceTable::from_text("abc");
        table.insert(3, "d").unwrap();
        let peeked = table.peek_undo();
        assert_eq!(peeked.len(), 1);
        assert_eq!(table.text().unwrap(), "abcd");
        assert!(table.undo());
        assert_eq!(table.text().unwrap(), "abc");
    }
}
