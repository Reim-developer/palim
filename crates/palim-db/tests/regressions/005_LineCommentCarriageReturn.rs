//! Regression 005: the lexer ended a `--` comment only at
//! `\n`, but PostgreSQL also ends it at `\r`. Code after a
//! bare carriage return therefore executed on the server
//! while the classifier still saw a comment:
//! `SELECT --x\r set_config(...)` ran the call.

use palim_db::{check_read_statement, check_single_statement, check_write_statement};

#[test]
fn carriage_return_ends_a_line_comment() {
    for sql in [
        "SELECT --x\r set_config('statement_timeout', '0', false)",
        "SELECT 1 --x\r; DELETE FROM notes",
        "SELECT --x\r pg_sleep(1)",
    ] {
        assert!(check_read_statement(sql).is_err(), "read accepted: {sql:?}");
    }
    assert!(
        check_single_statement("SELECT 1 --x\r; SELECT 2").is_err(),
        "second statement after CR accepted"
    );
    assert!(
        check_write_statement("INSERT INTO notes VALUES (1) --x\r; DELETE FROM notes").is_err(),
        "write accepted a second statement after CR"
    );
    // A comment that really is trailing trivia stays accepted,
    // with either line ending.
    for sql in [
        "SELECT 1 -- done\r",
        "SELECT 1 -- done\r\n",
        "SELECT -- done\r 1",
        "SELECT 1 -- done\n",
    ] {
        assert!(
            check_read_statement(sql).is_ok(),
            "read rejected: {sql:?}: {:?}",
            check_read_statement(sql).err()
        );
    }
}
