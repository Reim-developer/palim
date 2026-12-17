use std::fs::File;
use std::ops::Range;
use std::path::Path;

use memmap2::Mmap;

use crate::error::{Error, Result};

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

fn is_boundary(bytes: &[u8], position: usize) -> bool {
    position == 0
        || position == bytes.len()
        || bytes.get(position).is_some_and(|byte| byte & 0xc0 != 0x80)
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

enum Original {
    Owned(Vec<u8>),
    Mapped(Mmap),
}

impl Original {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(bytes) => bytes,
            Self::Mapped(map) => map,
        }
    }
}

/// A piece-table text buffer.
///
/// The original content is held once (memory-mapped when it comes from a
/// file) and never copied on edit; inserted text accumulates in an add
/// buffer, and the document is a list of pieces referencing the two.
/// Edits therefore cost O(pieces), independent of document size, and the
/// original bytes remain available for undo.
pub struct PieceTable {
    original: Original,
    add: Vec<u8>,
    pieces: Vec<Piece>,
    length: usize,
    undo_stack: Vec<Vec<Edit>>,
    redo_stack: Vec<Vec<Edit>>,
    open_transaction: Option<Vec<Edit>>,
    line_starts: Option<Vec<usize>>,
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
            original: Original::Owned(bytes),
            add: Vec::new(),
            pieces,
            length,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open_transaction: None,
            line_starts: None,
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
        let length = map.len();
        Ok(Self {
            original: Original::Mapped(map),
            add: Vec::new(),
            pieces: vec![Piece {
                source: Source::Original,
                start: 0,
                length,
            }],
            length,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            open_transaction: None,
            line_starts: None,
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
    pub fn piece_count(&self) -> usize {
        self.pieces.len()
    }

    fn source_slice(&self, source: Source) -> &[u8] {
        match source {
            Source::Original => self.original.as_slice(),
            Source::Add => &self.add,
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
        /* Single edits validate in place; multi-edit transactions
         * simulate against a scratch copy, since positions shift
         * as edits apply sequentially. */
        if let [edit] = edits {
            return match edit {
                Edit::Insert { position, .. } => {
                    *position <= self.length
                        && (*position == self.length
                            || self
                                .bytes_range(*position..*position + 1)
                                .is_ok_and(|byte| is_boundary(&byte, 0)))
                }
                Edit::Delete { position, text } => {
                    let end = position.saturating_add(text.len());
                    end <= self.length
                        && self
                            .bytes_range(*position..end)
                            .is_ok_and(|bytes| bytes == text.as_bytes())
                }
            };
        }
        let mut length = self.length;
        let mut scratch: Option<Vec<u8>> = None;
        let materialize = |scratch: &mut Option<Vec<u8>>| -> bool {
            if scratch.is_none() {
                match self.bytes_range(0..self.length) {
                    Ok(bytes) => *scratch = Some(bytes),
                    Err(_) => return false,
                }
            }
            true
        };
        for edit in edits {
            match edit {
                Edit::Insert { position, text } => {
                    if *position > length {
                        return false;
                    }
                    if !materialize(&mut scratch) {
                        return false;
                    }
                    let Some(bytes) = scratch.as_mut() else { return false };
                    if !is_boundary(bytes, *position) {
                        return false;
                    }
                    bytes.splice(*position..*position, text.bytes());
                    length += text.len();
                }
                Edit::Delete { position, text } => {
                    let end = position.saturating_add(text.len());
                    if end > length {
                        return false;
                    }
                    if !materialize(&mut scratch) {
                        return false;
                    }
                    let Some(bytes) = scratch.as_mut() else { return false };
                    if bytes[*position..end] != *text.as_bytes() {
                        return false;
                    }
                    bytes.drain(*position..end);
                    length -= text.len();
                }
            }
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
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Whether a redo step is available.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Number of undo steps currently available.
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    /// Number of redo steps currently available.
    #[must_use]
    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    fn apply(&mut self, edit: &Edit) {
        match edit {
            Edit::Insert { position, text } => self.apply_insert(*position, text),
            Edit::Delete { position, text } => {
                self.apply_delete(*position, text.len());
            }
        }
        self.line_starts = None;
    }

    fn apply_insert(&mut self, position: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        let add_start = self.add.len();
        self.add.extend_from_slice(text.as_bytes());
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
        if self.line_starts.is_some() {
            return;
        }
        let mut starts = vec![0];
        let mut offset = 0;
        for piece in &self.pieces {
            let slice = self.source_slice(piece.source);
            let bytes = &slice[piece.start..piece.start + piece.length];
            for (index, byte) in bytes.iter().enumerate() {
                if *byte == b'\n' {
                    starts.push(offset + index + 1);
                }
            }
            offset += piece.length;
        }
        self.line_starts = Some(starts);
    }

    /// Number of lines. An empty document is one empty line, and a
    /// trailing newline adds a final empty line.
    pub fn line_count(&mut self) -> usize {
        self.ensure_line_index();
        self.line_starts.as_ref().map_or(1, Vec::len)
    }

    /// Byte range of zero-based `line`, excluding the newline.
    pub fn line_range(&mut self, line: usize) -> Option<Range<usize>> {
        self.ensure_line_index();
        let starts = self.line_starts.as_ref()?;
        let start = *starts.get(line)?;
        let end = starts.get(line + 1).map_or(self.length, |next| next - 1);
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

    /// Byte offset of the start of zero-based `line`.
    pub fn line_start(&mut self, line: usize) -> Option<usize> {
        self.line_range(line).map(|range| range.start)
    }

    /// Finds every non-overlapping occurrence of `needle`, as byte
    /// positions, scanning piece by piece with overlap carry so matches
    /// spanning piece boundaries are found.
    #[must_use]
    pub fn find_all(&self, needle: &str) -> Vec<usize> {
        if needle.is_empty() || needle.len() > self.length {
            return Vec::new();
        }
        let needle = needle.as_bytes();
        let mut found = Vec::new();
        let mut carry: Vec<u8> = Vec::new();
        let mut carry_start = 0;
        let mut offset = 0;
        let mut next_allowed = 0;
        for piece in &self.pieces {
            let slice = self.source_slice(piece.source);
            let bytes = &slice[piece.start..piece.start + piece.length];
            let mut window = Vec::with_capacity(carry.len() + bytes.len());
            window.extend_from_slice(&carry);
            window.extend_from_slice(bytes);
            let window_start = if carry.is_empty() {
                offset
            } else {
                carry_start
            };
            let mut index = 0;
            while index + needle.len() <= window.len() {
                if &window[index..index + needle.len()] == needle {
                    let position = window_start + index;
                    if position >= next_allowed {
                        found.push(position);
                        next_allowed = position + needle.len();
                    }
                    index += needle.len();
                } else {
                    index += 1;
                }
            }
            let keep = (needle.len() - 1).min(window.len());
            carry = window[window.len() - keep..].to_vec();
            carry_start = window_start + window.len() - keep;
            offset += piece.length;
        }
        found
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
