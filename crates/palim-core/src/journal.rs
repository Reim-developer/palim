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

/// What the journal header at the start of a file says.
enum Header {
    /// No bytes at all: a fresh journal.
    Empty,
    /// Bytes that are not a journal header, or a truncated
    /// one. Nothing after them is reachable by recovery.
    BadMagic,
    /// A valid header: its byte length and the base it names
    /// (`None` for a legacy v1 journal).
    Valid {
        bytes: u64,
        base: Option<BaseFingerprint>,
    },
}

/// Reads until `buffer` is full or the file ends, returning
/// how many bytes were read. A short count is data (a torn
/// tail), not an error.
fn read_up_to(file: &mut File, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0_usize;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(filled)
}

/// Reads and validates only the journal header, however large
/// the file behind it is. Opening a journal for appending
/// needs the header length, not a replay of every record.
fn read_header(file: &mut File) -> Result<Header> {
    file.seek(SeekFrom::Start(0))?;
    let mut magic = [0_u8; 8];
    let read = read_up_to(file, &mut magic)?;
    if read == 0 {
        return Ok(Header::Empty);
    }
    if read < magic.len() {
        return Ok(Header::BadMagic);
    }
    if &magic == MAGIC {
        return Ok(Header::Valid {
            bytes: MAGIC.len() as u64,
            base: None,
        });
    }
    if &magic != MAGIC_V2 {
        return Ok(Header::BadMagic);
    }
    let mut fixed = [0_u8; 8 + 8 + 1];
    if read_up_to(file, &mut fixed)? < fixed.len() {
        return Ok(Header::BadMagic);
    }
    let len = u64::from_le_bytes(fixed[0..8].try_into().unwrap_or([0; 8]));
    let hash = u64::from_le_bytes(fixed[8..16].try_into().unwrap_or([0; 8]));
    let encoding_len = usize::from(fixed[16]);
    let mut encoding = vec![0_u8; encoding_len];
    if read_up_to(file, &mut encoding)? < encoding_len {
        return Ok(Header::BadMagic);
    }
    let Ok(encoding) = String::from_utf8(encoding) else {
        return Ok(Header::BadMagic);
    };
    Ok(Header::Valid {
        bytes: (MAGIC_V2.len() + fixed.len() + encoding_len) as u64,
        base: Some(BaseFingerprint {
            len,
            hash,
            encoding,
        }),
    })
}

/// CRC-32 of the next `length` bytes, streamed in bounded
/// chunks. `None` when the file ends first: a torn record is
/// detected without allocating its claimed length.
fn payload_crc(file: &mut File, length: u32) -> Result<Option<u32>> {
    let mut hasher = crc32fast::Hasher::new();
    let mut remaining = u64::from(length);
    let mut chunk = vec![0_u8; 64 * 1024];
    while remaining > 0 {
        let want = usize::try_from(remaining.min(chunk.len() as u64)).unwrap_or(chunk.len());
        let read = read_up_to(file, &mut chunk[..want])?;
        if read < want {
            return Ok(None);
        }
        hasher.update(&chunk[..read]);
        remaining -= read as u64;
    }
    Ok(Some(hasher.finalize()))
}

/// Streaming decoder for one record payload of exactly
/// `remaining` bytes. Every field is bounds-checked against
/// the payload length before it is allocated, so a corrupt
/// length inside a checksummed payload cannot allocate past
/// the record the checksum already bounded.
struct PayloadReader<'a> {
    file: &'a mut File,
    remaining: u64,
}

impl PayloadReader<'_> {
    fn take(&mut self, count: usize) -> Result<Option<Vec<u8>>> {
        if count as u64 > self.remaining {
            return Ok(None);
        }
        let mut bytes = vec![0_u8; count];
        if read_up_to(self.file, &mut bytes)? < count {
            return Ok(None);
        }
        self.remaining -= count as u64;
        Ok(Some(bytes))
    }

    fn u8(&mut self) -> Result<Option<u8>> {
        Ok(self.take(1)?.map(|bytes| bytes[0]))
    }

    fn u32(&mut self) -> Result<Option<u32>> {
        Ok(self
            .take(4)?
            .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap_or([0; 4]))))
    }

    fn u64(&mut self) -> Result<Option<u64>> {
        Ok(self
            .take(8)?
            .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap_or([0; 8]))))
    }
}

/// Decodes one transaction payload from the file at its
/// current position. `None` is a structurally invalid
/// payload; the caller treats it as a torn tail.
fn decode_transaction(file: &mut File, payload_len: u32) -> Result<Option<Vec<Edit>>> {
    let mut reader = PayloadReader {
        file,
        remaining: u64::from(payload_len),
    };
    let Some(count) = reader.u32()? else {
        return Ok(None);
    };
    /* Each edit carries at least a kind, a position, and a
     * length: a count the remaining payload cannot hold is
     * invalid before any edit is read. */
    if u64::from(count) > reader.remaining / 13 {
        return Ok(None);
    }
    let mut edits = Vec::new();
    for _ in 0..count {
        let (Some(kind), Some(position), Some(text_len)) =
            (reader.u8()?, reader.u64()?, reader.u32()?)
        else {
            return Ok(None);
        };
        let Ok(position) = usize::try_from(position) else {
            return Ok(None);
        };
        let Ok(text_len) = usize::try_from(text_len) else {
            return Ok(None);
        };
        let Some(text) = reader.take(text_len)? else {
            return Ok(None);
        };
        let Ok(text) = String::from_utf8(text) else {
            return Ok(None);
        };
        edits.push(match kind {
            1 => Edit::Insert { position, text },
            2 => Edit::Delete { position, text },
            _ => return Ok(None),
        });
    }
    Ok((reader.remaining == 0).then_some(edits))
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
            /* Only the header is read: replaying every record
             * to learn its length made opening a journal cost
             * a whole second recovery pass over the file. */
            match read_header(&mut file)? {
                Header::Valid { bytes, .. } => bytes,
                Header::Empty | Header::BadMagic => 0,
            }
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
        /* Header and payload are written as two writes rather
         * than one copied record: a crash between them is the
         * torn tail recovery already ignores, and a large
         * transaction is not duplicated to append it. */
        let mut header = [0_u8; 8];
        header[..4].copy_from_slice(&length.to_le_bytes());
        header[4..].copy_from_slice(&crc32(&payload).to_le_bytes());
        self.file.write_all(&header)?;
        self.file.write_all(&payload)?;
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
        /* Truncate through a second handle: the append
         * handle cannot set_len on Windows (append access
         * is not write access there, and the write option
         * is ignored beside append). The append handle
         * stays valid; its writes still land at the end,
         * which is now the end of the new header. */
        let mut file = OpenOptions::new().write(true).open(&self.path)?;
        file.set_len(0)?;
        file.write_all(&header)?;
        file.sync_data()?;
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
        /* Second handle for the truncation, as in
         * checkpoint: the append handle cannot set_len on
         * Windows. */
        let file = OpenOptions::new().write(true).open(&self.path)?;
        file.set_len(self.header_bytes)?;
        file.sync_data()?;
        Ok(())
    }

    /// Reads and validates the journal at `path`. A missing or empty
    /// journal replays as no transactions. Parsing stops at the first
    /// incomplete or checksum-failing record; everything before it is
    /// valid, and the tail is reported through [`Replay::torn_tail`].
    ///
    /// Records are streamed and validated one at a time: the
    /// header is checked before any record is read, each
    /// record's length is bounded before its payload is
    /// touched, and its checksum is verified in bounded
    /// chunks before it is decoded. A corrupt or hostile file
    /// is therefore refused at the first bad record without
    /// first reading the whole file into memory, however large
    /// it is; transient memory is one chunk plus the decoded
    /// transactions this call returns.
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
        let (header_bytes, base) = match read_header(&mut file)? {
            Header::Empty => return Ok(Replay::default()),
            Header::BadMagic => {
                return Ok(Replay {
                    torn_tail: true,
                    ..Replay::default()
                });
            }
            Header::Valid { bytes, base } => (bytes, base),
        };
        let mut offset = header_bytes;
        let mut transactions = Vec::new();
        let mut transaction_ends = Vec::new();
        let mut torn_tail = false;
        loop {
            let mut header = [0_u8; 8];
            let read = read_up_to(&mut file, &mut header)?;
            if read == 0 {
                break;
            }
            if read < header.len() {
                torn_tail = true;
                break;
            }
            let length = u32::from_le_bytes(header[..4].try_into().unwrap_or([0; 4]));
            let checksum = u32::from_le_bytes(header[4..].try_into().unwrap_or([0; 4]));
            if length > MAX_RECORD {
                torn_tail = true;
                break;
            }
            let payload_start = offset + header.len() as u64;
            /* The checksum pass streams the payload without
             * allocating it; only a payload that verifies is
             * sought back to and decoded. */
            match payload_crc(&mut file, length)? {
                Some(actual) if actual == checksum => {}
                _ => {
                    torn_tail = true;
                    break;
                }
            }
            file.seek(SeekFrom::Start(payload_start))?;
            let Some(edits) = decode_transaction(&mut file, length)? else {
                torn_tail = true;
                break;
            };
            transactions.push(edits);
            offset = payload_start + u64::from(length);
            transaction_ends.push(offset);
        }
        Ok(Replay {
            transactions,
            transaction_ends,
            valid_bytes: offset,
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
