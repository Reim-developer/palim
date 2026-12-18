use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::buffer::Edit;
use crate::error::{Error, Result};

const MAGIC: &[u8; 8] = b"PALMJRN1";
const MAGIC_V2: &[u8; 8] = b"PALMJRN2";

/// Identity of the document state a journal's edits apply to.
///
/// Decoded-text length, a hash of its head and tail, and the
/// encoding it was decoded with. Recovery refuses to replay onto
/// a different base instead of corrupting the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseFingerprint {
    /// Decoded text length in bytes.
    pub len: u64,
    /// FNV-1a hash of the length and head/tail samples.
    pub hash: u64,
    /// Encoding label the base was decoded with.
    pub encoding: String,
}

impl BaseFingerprint {
    /// Fingerprints decoded text from its head and tail samples
    /// (each up to 64 KiB), so huge documents are not hashed whole.
    #[must_use]
    pub fn of_text(len: usize, head: &[u8], tail: &[u8], encoding: &str) -> Self {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        mix(&(len as u64).to_le_bytes());
        mix(head);
        mix(tail);
        Self {
            len: len as u64,
            hash,
            encoding: encoding.to_owned(),
        }
    }

    fn header(&self) -> Vec<u8> {
        let mut header = Vec::with_capacity(8 + 8 + 8 + 1 + self.encoding.len());
        header.extend_from_slice(MAGIC_V2);
        header.extend_from_slice(&self.len.to_le_bytes());
        header.extend_from_slice(&self.hash.to_le_bytes());
        header.push(u8::try_from(self.encoding.len()).unwrap_or(0));
        header.extend_from_slice(self.encoding.as_bytes());
        header
    }
}
const MAX_RECORD: u32 = 256 * 1024 * 1024;

/* CRC-32 from crc32fast, never a local table or bit loop. */
fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

fn encode_transaction(edits: &[Edit]) -> Result<Vec<u8>> {
    let count = u32::try_from(edits.len()).map_err(|_| Error::RecordTooLarge)?;
    let mut payload = Vec::new();
    payload.extend_from_slice(&count.to_le_bytes());
    for edit in edits {
        let (kind, position, text) = match edit {
            Edit::Insert { position, text } => (1_u8, *position, text),
            Edit::Delete { position, text } => (2_u8, *position, text),
        };
        let position = u64::try_from(position).map_err(|_| Error::RecordTooLarge)?;
        let text_len = u32::try_from(text.len()).map_err(|_| Error::RecordTooLarge)?;
        payload.push(kind);
        payload.extend_from_slice(&position.to_le_bytes());
        payload.extend_from_slice(&text_len.to_le_bytes());
        payload.extend_from_slice(text.as_bytes());
    }
    if u32::try_from(payload.len()).map_err(|_| Error::RecordTooLarge)? > MAX_RECORD {
        return Err(Error::RecordTooLarge);
    }
    Ok(payload)
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(count)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|bytes| {
            u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ])
        })
    }
}

fn decode_transaction(payload: &[u8]) -> Option<Vec<Edit>> {
    let mut reader = Reader {
        bytes: payload,
        offset: 0,
    };
    let count = reader.u32()?;
    let mut edits = Vec::new();
    for _ in 0..count {
        let kind = reader.u8()?;
        let position = usize::try_from(reader.u64()?).ok()?;
        let text_len = usize::try_from(reader.u32()?).ok()?;
        let text = String::from_utf8(reader.take(text_len)?.to_vec()).ok()?;
        edits.push(match kind {
            1 => Edit::Insert { position, text },
            2 => Edit::Delete { position, text },
            _ => return None,
        });
    }
    if reader.offset == payload.len() {
        Some(edits)
    } else {
        None
    }
}

/// Outcome of reading a journal file.
#[derive(Clone, Debug, Default)]
pub struct Replay {
    /// Valid transactions, in append order.
    pub transactions: Vec<Vec<Edit>>,
    /// Byte offset just past each transaction, for truncating a
    /// prefix that fails validation against the document.
    pub transaction_ends: Vec<u64>,
    /// Bytes of valid journal prefix.
    pub valid_bytes: u64,
    /// Bytes of journal header (the empty-journal size).
    pub header_bytes: u64,
    /// Whether a torn or corrupt tail was found and ignored.
    pub torn_tail: bool,
    /// Base the edits apply to; `None` for a legacy v1 journal.
    pub base: Option<BaseFingerprint>,
}

/// An append-only, checksummed, write-ahead edit journal.
///
/// Each record is one transaction: a length, a CRC-32 of the payload,
/// and the encoded edits. Appends are flushed with `sync_data` before
/// returning, so once an edit is acknowledged it survives a process
/// crash or power loss that preserves flushed data. On recovery, the
/// valid prefix is replayed and a torn tail (a partial final record
/// from a crash mid-append) is ignored rather than applied.
pub struct Journal {
    file: File,
    path: PathBuf,
    header_bytes: u64,
}

impl Journal {
    /// Opens (creating if needed) the journal at `path` for appending.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be opened or written.
    pub fn open(path: &Path, base: &BaseFingerprint) -> Result<Self> {
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        let existing = file.metadata()?.len();
        let header_bytes = if existing == 0 {
            let header = base.header();
            file.write_all(&header)?;
            file.sync_data()?;
            header.len() as u64
        } else {
            Self::replay(path)?.header_bytes
        };
        Ok(Self {
            file,
            path: path.to_path_buf(),
            header_bytes,
        })
    }

    /// Truncates the journal to `valid_bytes`, dropping a torn
    /// tail so later appends stay reachable by recovery. A
    /// `valid_bytes` of zero (bad magic) rewrites the header.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the journal cannot be truncated.
    pub fn truncate_to(path: &Path, valid_bytes: u64, base: &BaseFingerprint) -> Result<()> {
        if valid_bytes == 0 {
            return Self::reset(path, base);
        }
        let file = OpenOptions::new().write(true).open(path)?;
        file.set_len(valid_bytes)?;
        file.sync_data()?;
        Ok(())
    }

    /// Rewrites the journal as an empty one for `base`, discarding
    /// every recorded transaction.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the journal cannot be written.
    pub fn reset(path: &Path, base: &BaseFingerprint) -> Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)?;
        file.write_all(&base.header())?;
        file.sync_data()?;
        Ok(())
    }

    /// Path of the journal file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends one transaction and flushes it to storage before
    /// returning. This is the write-ahead step: callers journal first,
    /// then apply the edit in memory.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if writing or flushing fails, or
    /// [`Error::RecordTooLarge`] if the transaction exceeds the record
    /// format.
    pub fn append(&mut self, edits: &[Edit]) -> Result<()> {
        if edits.is_empty() {
            return Ok(());
        }
        let payload = encode_transaction(edits)?;
        let length = u32::try_from(payload.len()).map_err(|_| Error::RecordTooLarge)?;
        let mut record = Vec::with_capacity(payload.len() + 8);
        record.extend_from_slice(&length.to_le_bytes());
        record.extend_from_slice(&crc32(&payload).to_le_bytes());
        record.extend_from_slice(&payload);
        self.file.write_all(&record)?;
        self.file.sync_data()?;
        Ok(())
    }

    /// Truncates the journal back to its header after a successful save
    /// (checkpoint), and flushes the truncation.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if truncation or flushing fails.
    pub fn checkpoint(&mut self, base: &BaseFingerprint) -> Result<()> {
        let header = base.header();
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header)?;
        self.file.sync_data()?;
        self.header_bytes = header.len() as u64;
        Ok(())
    }

    /// Truncates back to the existing header, keeping its base.
    /// Used when the document moves away and this journal's base
    /// file is unchanged.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if truncation or flushing fails.
    pub fn checkpoint_keep_header(&mut self) -> Result<()> {
        self.file.set_len(self.header_bytes)?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.sync_data()?;
        Ok(())
    }

    /// Reads and validates the journal at `path`. A missing or empty
    /// journal replays as no transactions. Parsing stops at the first
    /// incomplete or checksum-failing record; everything before it is
    /// valid, and the tail is reported through [`Replay::torn_tail`].
    ///
    /// # Errors
    ///
    /// Returns an I/O error if an existing journal cannot be read.
    pub fn replay(path: &Path) -> Result<Replay> {
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Replay::default());
            }
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if bytes.is_empty() {
            return Ok(Replay::default());
        }
        let bad_magic = Replay {
            torn_tail: true,
            ..Replay::default()
        };
        if bytes.len() < MAGIC.len() {
            return Ok(bad_magic);
        }
        let (mut offset, base) = if &bytes[..MAGIC.len()] == MAGIC {
            (MAGIC.len(), None)
        } else if &bytes[..MAGIC_V2.len()] == MAGIC_V2 {
            let mut reader = Reader {
                bytes: &bytes,
                offset: MAGIC_V2.len(),
            };
            let parsed = (|| {
                let len = reader.u64()?;
                let hash = reader.u64()?;
                let encoding_len = usize::from(reader.u8()?);
                let encoding = String::from_utf8(reader.take(encoding_len)?.to_vec()).ok()?;
                Some((
                    reader.offset,
                    BaseFingerprint {
                        len,
                        hash,
                        encoding,
                    },
                ))
            })();
            match parsed {
                Some((offset, base)) => (offset, Some(base)),
                None => return Ok(bad_magic),
            }
        } else {
            return Ok(bad_magic);
        };
        let header_bytes = offset as u64;
        let mut transactions = Vec::new();
        let mut transaction_ends = Vec::new();
        let mut torn_tail = false;
        loop {
            if offset == bytes.len() {
                break;
            }
            let Some(header) = bytes.get(offset..offset + 8) else {
                torn_tail = true;
                break;
            };
            let length = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
            let checksum = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
            if length > MAX_RECORD {
                torn_tail = true;
                break;
            }
            let payload_start = offset + 8;
            let payload_end = payload_start + length as usize;
            let Some(payload) = bytes.get(payload_start..payload_end) else {
                torn_tail = true;
                break;
            };
            if crc32(payload) != checksum {
                torn_tail = true;
                break;
            }
            let Some(edits) = decode_transaction(payload) else {
                torn_tail = true;
                break;
            };
            transactions.push(edits);
            offset = payload_end;
            transaction_ends.push(offset as u64);
        }
        Ok(Replay {
            transactions,
            transaction_ends,
            valid_bytes: offset as u64,
            header_bytes,
            torn_tail,
            base,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> (tempfile::TempDir, PathBuf) {
        let guard = tempfile::tempdir().unwrap();
        let path = guard.path().join(name);
        (guard, path)
    }

    #[test]
    fn append_and_replay_round_trip() {
        let (_temp_guard_115, path) = temp_path("round-trip");
        let _ = std::fs::remove_file(&path);
        let base = BaseFingerprint::of_text(0, b"", b"", "UTF-8");
        let mut journal = Journal::open(&path, &base).unwrap();
        journal
            .append(&[Edit::Insert {
                position: 0,
                text: "hello".to_owned(),
            }])
            .unwrap();
        journal
            .append(&[Edit::Delete {
                position: 0,
                text: "h".to_owned(),
            }])
            .unwrap();
        drop(journal);
        let replay = Journal::replay(&path).unwrap();
        assert_eq!(replay.transactions.len(), 2);
        assert!(!replay.torn_tail);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn torn_tail_is_ignored() {
        let (_temp_guard_116, path) = temp_path("torn");
        let _ = std::fs::remove_file(&path);
        let base = BaseFingerprint::of_text(0, b"", b"", "UTF-8");
        let mut journal = Journal::open(&path, &base).unwrap();
        journal
            .append(&[Edit::Insert {
                position: 0,
                text: "kept".to_owned(),
            }])
            .unwrap();
        drop(journal);
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[9, 9, 9]).unwrap();
        drop(file);
        let replay = Journal::replay(&path).unwrap();
        assert_eq!(replay.transactions.len(), 1);
        assert!(replay.torn_tail);
        std::fs::remove_file(path).unwrap();
    }
}
