//! Regression 011: journal replay read the whole file into
//! memory before validating anything, so a corrupt or
//! hostile journal of hundreds of mebibytes was allocated
//! whole before its bad magic, oversized record, or failed
//! checksum was noticed, and opening a journal replayed
//! every record just to learn the header length. Replay now
//! streams and validates record by record, stopping at the
//! first bad one, and opening reads only the header.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use palim_core::{BaseFingerprint, Edit, Journal};

fn temp_path() -> (tempfile::TempDir, PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let path = guard.path().join("journal");
    (guard, path)
}

fn base() -> BaseFingerprint {
    BaseFingerprint::of_text(0, b"", b"", "UTF-8")
}

fn journal_with_one_transaction(path: &PathBuf) -> u64 {
    let mut journal = Journal::open(path, &base()).unwrap();
    journal
        .append(&[Edit::Insert {
            position: 0,
            text: "kept".to_owned(),
        }])
        .unwrap();
    drop(journal);
    std::fs::metadata(path).unwrap().len()
}

fn append_bytes(path: &PathBuf, bytes: &[u8]) {
    let mut file = OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

#[test]
fn bad_magic_in_a_huge_file_is_refused_from_the_header() {
    let (_guard, path) = temp_path();
    let mut file = File::create(&path).unwrap();
    file.write_all(b"NOPE").unwrap();
    /* Sparse: the file claims 64 MiB without holding it. */
    file.set_len(64 * 1024 * 1024).unwrap();
    drop(file);
    let replay = Journal::replay(&path).unwrap();
    assert!(replay.torn_tail);
    assert!(replay.transactions.is_empty());
    assert_eq!(replay.valid_bytes, 0);
}

#[test]
fn oversized_record_stops_replay_at_the_valid_prefix() {
    let (_guard, path) = temp_path();
    let valid = journal_with_one_transaction(&path);
    let mut garbage = Vec::new();
    garbage.extend_from_slice(&u32::MAX.to_le_bytes());
    garbage.extend_from_slice(&0_u32.to_le_bytes());
    garbage.resize(garbage.len() + 1024 * 1024, 0);
    append_bytes(&path, &garbage);
    let replay = Journal::replay(&path).unwrap();
    assert_eq!(replay.transactions.len(), 1);
    assert!(replay.torn_tail);
    assert_eq!(replay.valid_bytes, valid);
}

#[test]
fn record_claiming_more_than_the_file_holds_is_torn() {
    let (_guard, path) = temp_path();
    let valid = journal_with_one_transaction(&path);
    let mut garbage = Vec::new();
    garbage.extend_from_slice(&1_000_000_u32.to_le_bytes());
    garbage.extend_from_slice(&0_u32.to_le_bytes());
    garbage.extend_from_slice(b"short");
    append_bytes(&path, &garbage);
    let replay = Journal::replay(&path).unwrap();
    assert_eq!(replay.transactions.len(), 1);
    assert!(replay.torn_tail);
    assert_eq!(replay.valid_bytes, valid);
}

#[test]
fn bad_checksum_stops_before_the_trailing_bytes() {
    let (_guard, path) = temp_path();
    let valid = journal_with_one_transaction(&path);
    let mut garbage = Vec::new();
    garbage.extend_from_slice(&4_u32.to_le_bytes());
    garbage.extend_from_slice(&0_u32.to_le_bytes());
    garbage.extend_from_slice(b"junk");
    garbage.resize(garbage.len() + 1024 * 1024, 0);
    append_bytes(&path, &garbage);
    let replay = Journal::replay(&path).unwrap();
    assert_eq!(replay.transactions.len(), 1);
    assert!(replay.torn_tail);
    assert_eq!(replay.valid_bytes, valid);
}

#[test]
fn many_records_replay_in_order_with_exact_ends() {
    let (_guard, path) = temp_path();
    let mut journal = Journal::open(&path, &base()).unwrap();
    for index in 0..200 {
        journal
            .append(&[Edit::Insert {
                position: index,
                text: "x".to_owned(),
            }])
            .unwrap();
    }
    drop(journal);
    let replay = Journal::replay(&path).unwrap();
    assert_eq!(replay.transactions.len(), 200);
    assert!(!replay.torn_tail);
    assert_eq!(replay.valid_bytes, std::fs::metadata(&path).unwrap().len());
    assert_eq!(replay.transaction_ends.len(), 200);
    assert!(replay
        .transaction_ends
        .windows(2)
        .all(|pair| pair[0] < pair[1]));
    assert_eq!(
        replay.transaction_ends.last().copied(),
        Some(replay.valid_bytes)
    );
}

#[test]
fn opening_reads_the_header_without_replaying() {
    let (_guard, path) = temp_path();
    journal_with_one_transaction(&path);
    let header_bytes = Journal::replay(&path).unwrap().header_bytes;
    append_bytes(&path, &vec![0_u8; 1024 * 1024]);
    /* Opening must learn the header length from the header
     * alone; checkpointing to it then truncates exactly
     * there, whatever follows. */
    let mut journal = Journal::open(&path, &base()).unwrap();
    journal.checkpoint_keep_header().unwrap();
    drop(journal);
    assert_eq!(std::fs::metadata(&path).unwrap().len(), header_bytes);
    let replay = Journal::replay(&path).unwrap();
    assert!(replay.transactions.is_empty());
    assert!(!replay.torn_tail);
}
