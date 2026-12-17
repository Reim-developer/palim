use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::buffer::{Edit, PieceTable};
use crate::error::Result;
use crate::journal::Journal;

/// What journal recovery found when a document was opened.
#[derive(Clone, Copy, Debug, Default)]
pub struct Recovery {
    /// Transactions replayed from the journal.
    pub transactions: usize,
    /// Whether a torn journal tail was ignored.
    pub torn_tail: bool,
}

/// A text document backed by a file, a piece table, and a write-ahead
/// journal.
///
/// Every edit, undo, and redo is appended to the journal and flushed
/// before it is applied in memory. If the process dies before saving,
/// reopening the document replays the journal and restores the exact
/// unsaved state, including undo history for the replayed transactions.
/// Saving writes a temporary file in the same directory, flushes it,
/// renames it over the original, flushes the directory, and only then
/// checkpoints (truncates) the journal.
pub struct Document {
    table: PieceTable,
    journal: Journal,
    path: PathBuf,
    recovery: Recovery,
    dirty: bool,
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

    /// Opens the document at `path`, memory-mapping its content and
    /// replaying any journal left by a previous session. A missing file
    /// opens as an empty document that will be created on save.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file or journal cannot be read.
    pub fn open(path: &Path) -> Result<Self> {
        let journal_path = Self::journal_path_for(path);
        let replay = Journal::replay(&journal_path)?;
        let mut table = if path.exists() {
            PieceTable::open_mapped(path)?
        } else {
            PieceTable::from_bytes(Vec::new())
        };
        let transactions = replay.transactions.len();
        for edits in &replay.transactions {
            table.apply_transaction(edits);
        }
        let journal = Journal::open(&journal_path)?;
        Ok(Self {
            table,
            journal,
            path: path.to_path_buf(),
            recovery: Recovery {
                transactions,
                torn_tail: replay.torn_tail,
            },
            dirty: transactions > 0,
        })
    }

    /// Path of the document file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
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

    /// Inserts `text` at byte `position`, journaling before applying.
    ///
    /// # Errors
    ///
    /// Returns an error if the position is invalid or journaling fails;
    /// on journal failure the edit is not applied.
    pub fn insert(&mut self, position: usize, text: &str) -> Result<()> {
        let edit = self.table.prepare_insert(position, text)?;
        self.journal.append(std::slice::from_ref(&edit))?;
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
        let edit = self.table.prepare_delete(range)?;
        self.journal.append(std::slice::from_ref(&edit))?;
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
        self.journal.append(edits)?;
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
        self.journal.append(&effective)?;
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
        self.journal.append(&effective)?;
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
    /// Returns an I/O error if any step fails. On failure before the
    /// rename, the original file and journal are untouched.
    pub fn save(&mut self) -> Result<()> {
        let directory = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        fs::create_dir_all(&directory)?;
        let temp_path = directory.join(format!(".palim-save-{}", std::process::id()));
        {
            let mut temp = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&temp_path)?;
            self.table.write_to(&mut temp)?;
            temp.flush()?;
            temp.sync_data()?;
        }
        fs::rename(&temp_path, &self.path)?;
        sync_directory(&directory)?;
        self.journal.checkpoint()?;
        self.dirty = false;
        Ok(())
    }
}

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

    fn temp_document(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("palim-document-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory.join("note.txt")
    }

    #[test]
    fn unsaved_edits_survive_reopen() {
        let path = temp_document("recover");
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
        document.save().unwrap();
        assert!(!document.is_dirty());
        drop(document);
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.recovery().transactions, 0);
        assert_eq!(document.table().text().unwrap(), "hello world");
    }

    #[test]
    fn undo_is_journaled_and_recovered() {
        let path = temp_document("undo");
        fs::write(&path, "abc").unwrap();
        {
            let mut document = Document::open(&path).unwrap();
            document.insert(3, "d").unwrap();
            assert!(document.undo().unwrap());
        }
        let mut document = Document::open(&path).unwrap();
        assert_eq!(document.table().text().unwrap(), "abc");
    }
}
