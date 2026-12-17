use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::buffer::Edit;
use crate::error::{Error, Result};

const MAGIC: &[u8; 8] = b"PALMJRN1";
const MAX_RECORD: u32 = 256 * 1024 * 1024;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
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
    /// Bytes of valid journal prefix.
    pub valid_bytes: u64,
    /// Whether a torn or corrupt tail was found and ignored.
    pub torn_tail: bool,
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
}

impl Journal {
    /// Opens (creating if needed) the journal at `path` for appending.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if the file cannot be opened or written.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        if file.metadata()?.len() == 0 {
            file.write_all(MAGIC)?;
            file.sync_data()?;
        }
        Ok(Self {
            file,
            path: path.to_path_buf(),
        })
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
    pub fn checkpoint(&mut self) -> Result<()> {
        self.file.set_len(MAGIC.len() as u64)?;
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
        if bytes.len() < MAGIC.len() || &bytes[..MAGIC.len()] != MAGIC {
            return Ok(Replay {
                transactions: Vec::new(),
                valid_bytes: 0,
                torn_tail: true,
            });
        }
        let mut offset = MAGIC.len();
        let mut transactions = Vec::new();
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
        }
        Ok(Replay {
            transactions,
            valid_bytes: offset as u64,
            torn_tail,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("palim-journal-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn append_and_replay_round_trip() {
        let path = temp_path("round-trip");
        let _ = std::fs::remove_file(&path);
        let mut journal = Journal::open(&path).unwrap();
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
        let path = temp_path("torn");
        let _ = std::fs::remove_file(&path);
        let mut journal = Journal::open(&path).unwrap();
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
