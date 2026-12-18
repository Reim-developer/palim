//! Regression 006: the statement size cap was checked only
//! after tokenizing, so a multi-megabyte statement paid the
//! full tokenization cost (hundreds of MiB of tokens at
//! 64 MiB of input) before being refused for its size. The
//! cap is now checked on the byte length first, which makes
//! refusing oversized input effectively free.

use std::time::{Duration, Instant};

use palim_db::{check_read_statement, check_single_statement, check_write_statement, DbError};

#[test]
fn oversized_statement_is_refused_before_tokenizing() {
    // 8 MiB of tiny words: tokenizing this allocates millions
    // of word tokens, while a length check is instant. The
    // bound is generous for the length check and far below
    // what tokenizing costs.
    let sql = format!("SELECT {}", "x ".repeat(4 * 1024 * 1024));
    let started = Instant::now();
    for result in [
        check_single_statement(&sql),
        check_read_statement(&sql),
        check_write_statement(&sql),
    ] {
        assert!(
            matches!(result, Err(DbError::InvalidRequest(_))),
            "oversized statement not refused for size: {result:?}"
        );
    }
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "refusing oversized input took {:?}; the cap must precede tokenizing",
        started.elapsed()
    );
}
