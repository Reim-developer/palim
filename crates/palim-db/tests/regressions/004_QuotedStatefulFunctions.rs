//! Regression 004: the statement classifier skipped quoted
//! identifiers entirely, so a stateful PostgreSQL function
//! called through a quoted, bracketed, or Unicode-escaped
//! name (`"set_config"(...)`, `[pg_sleep](...)`,
//! `U&"set\005fconfig"(...)`) was not recognized as a call
//! and executed. Several stateful functions were also
//! missing from the denylist outright. Quoted identifiers
//! now reach the function-call check decoded, while a
//! quoted name that is not called stays a plain identifier.

use palim_db::{check_read_statement, check_write_statement};

#[test]
fn quoted_stateful_function_names_are_rejected() {
    for sql in [
        "SELECT \"set_config\"('statement_timeout', '0', false)",
        "SELECT \"pg_sleep\"(1)",
        "SELECT \"nextval\"('notes_id_seq')",
        "SELECT \"setval\"('notes_id_seq', 1)",
        "SELECT \"pg_advisory_lock\"(1)",
        "SELECT `set_config`('statement_timeout', '0', false)",
        "SELECT [set_config]('statement_timeout', '0', false)",
        "SELECT [pg_sleep](1)",
        "SELECT \"pg_catalog\".\"set_config\"('statement_timeout', '0', false)",
        "SELECT pg_catalog.\"set_config\"('statement_timeout', '0', false)",
        "SELECT \"pg_catalog\".set_config('statement_timeout', '0', false)",
        // Unicode-escaped identifiers, default and named escape.
        "SELECT U&\"set_config\"('statement_timeout', '0', false)",
        "SELECT U&\"set\\005fconfig\"('statement_timeout', '0', false)",
        "SELECT U&\"pg\\005fsleep\"(1)",
        "SELECT U&\"set\\+00005fconfig\"('statement_timeout', '0', false)",
        "SELECT U&\"set!005fconfig\" UESCAPE '!' ('statement_timeout', '0', false)",
        "SELECT U&\"set!005fconfig\" /*x*/ UESCAPE /*y*/ '!' ('statement_timeout', '0', false)",
        "SELECT U&\"\\0073et_config\"('statement_timeout', '0', false)",
        "SELECT u&\"nextval\"('notes_id_seq')",
        "SELECT \"set_config\" /*x*/ ('statement_timeout', '0', false)",
    ] {
        assert!(check_read_statement(sql).is_err(), "read accepted: {sql}");
    }
    for sql in [
        "UPDATE notes SET body = \"set_config\"('statement_timeout', '0', false)",
        "INSERT INTO notes VALUES (U&\"nextval\"('notes_id_seq'))",
        "DELETE FROM notes WHERE \"pg_sleep\"(1) IS NULL",
    ] {
        assert!(check_write_statement(sql).is_err(), "write accepted: {sql}");
    }
}

#[test]
fn missing_stateful_functions_are_rejected() {
    for sql in [
        "SELECT pg_advisory_xact_lock(1)",
        "SELECT pg_advisory_xact_lock_shared(1)",
        "SELECT pg_try_advisory_xact_lock(1)",
        "SELECT lo_create(0)",
        "SELECT lo_unlink(1)",
        "SELECT pg_stat_reset()",
        "SELECT dblink_connect('host=example.com')",
        "SELECT setseed(0.5)",
        "SELECT pg_notify('channel', 'payload')",
        "SELECT \"pg_notify\"('channel', 'payload')",
    ] {
        assert!(check_read_statement(sql).is_err(), "read accepted: {sql}");
    }
}

#[test]
fn quoted_identifiers_that_are_not_stateful_calls_still_read() {
    for sql in [
        "SELECT \"delete\" FROM notes",
        "SELECT \"set_config\" FROM notes",
        "SELECT [delete], `update` FROM notes",
        "SELECT U&\"delete\" FROM notes",
        "SELECT \"abs\"(-1)",
        "SELECT \"replace\"(body, 'a', 'b') FROM notes",
        "SELECT pg_catalog.abs(-1)",
    ] {
        assert!(
            check_read_statement(sql).is_ok(),
            "read rejected: {sql}: {:?}",
            check_read_statement(sql).err()
        );
    }
}
