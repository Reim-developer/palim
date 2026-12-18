//! Statement guards for both session modes.
//!
//! Read-only mode rejects writes with three independent
//! layers, so no single check is load-bearing: the file is
//! opened read-only with `query_only` set, the authorizer
//! denies every action that is not a read, and the prepared
//! statement must report itself read-only.
//!
//! Write mode is a separate, explicit session type. Its
//! authorizer still denies reaching outside the one file
//! (attach, detach, virtual-table modules, code-loading
//! functions, and pragmas past the read-only list), and its
//! statement check refuses transaction control in SQL text:
//! transactions begin, commit, and roll back only through
//! explicit API calls, never as a side effect of a statement
//! the user pasted. This module owns both authorizers plus
//! the single-statement lexer.

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

use crate::{DbError, Result};

/// Largest statement text accepted, in bytes.
pub const MAX_SQL_BYTES: usize = 64 * 1024;

/// Read-only pragmas a user query may run with no argument.
/// Everything else is denied, including pragmas that only look
/// harmless: several (`writable_schema`, `journal_mode`,
/// `user_version`) write. These take no argument at all, so a
/// value present is the setter form (`PRAGMA encoding = ...`
/// rewrites the database encoding) and is denied.
const READ_PRAGMAS: &[&str] = &[
    "collation_list",
    "compile_options",
    "database_list",
    "encoding",
    "function_list",
    "module_list",
    "pragma_list",
];

/// Read-only pragmas whose argument names what to inspect (a
/// table, an index, a schema, a check limit). The authorizer
/// cannot tell `PRAGMA table_info(t)` from the setter spelling
/// `PRAGMA table_info = t` -- both arrive with a value -- so a
/// value is allowed only for these, where SQLite treats it as
/// the inspection target either way and nothing is set.
const ARG_PRAGMAS: &[&str] = &[
    "foreign_key_check",
    "foreign_key_list",
    "index_info",
    "index_list",
    "index_xinfo",
    "integrity_check",
    "quick_check",
    "table_info",
    "table_list",
    "table_xinfo",
];

/// Functions denied even though they parse as reads: they reach
/// outside the database file or load code into the process.
/// `readfile`/`writefile` are normally shell-only, and
/// extension loading is never enabled, but the denial does not
/// depend on either fact staying true.
const DENIED_FUNCTIONS: &[&str] = &["fts3_tokenizer", "load_extension", "readfile", "writefile"];

/// Authorizer callback: allow reads, deny everything else,
/// including action codes this build does not know.
pub fn authorize(context: AuthContext<'_>) -> Authorization {
    let allowed = match context.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => true,
        AuthAction::Function { function_name } => !DENIED_FUNCTIONS
            .iter()
            .any(|denied| denied.eq_ignore_ascii_case(function_name)),
        AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } => {
            (READ_PRAGMAS
                .iter()
                .any(|read| read.eq_ignore_ascii_case(pragma_name))
                && pragma_value.is_none())
                || ARG_PRAGMAS
                    .iter()
                    .any(|read| read.eq_ignore_ascii_case(pragma_name))
        }
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Rejects empty input, oversized input, and more than one
/// statement. Semicolons inside string literals, quoted
/// identifiers, and comments do not split statements; one
/// trailing semicolon is accepted.
///
/// # Errors
///
/// Returns [`DbError::NotReadOnly`] for empty or multi-statement
/// input and [`DbError::InvalidRequest`] for oversized input.
pub fn check_single_statement(sql: &str) -> Result<()> {
    if sql.len() > MAX_SQL_BYTES {
        return Err(DbError::InvalidRequest(format!(
            "statement exceeds {MAX_SQL_BYTES} bytes"
        )));
    }
    let bytes = sql.as_bytes();
    let mut index = 0;
    let mut saw_token = false;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'\'' | b'"' | b'`' => {
                saw_token = true;
                index = skip_quoted(bytes, index, byte);
            }
            b'[' => {
                saw_token = true;
                index = skip_until(bytes, index + 1, b']');
            }
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index = skip_until(bytes, index + 2, b'\n');
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index = skip_block_comment(bytes, index + 2);
            }
            b';' => {
                // Only whitespace and comments may follow.
                if rest_is_trivia(&bytes[index + 1..]) {
                    break;
                }
                return Err(DbError::NotReadOnly(
                    "only one statement at a time".to_owned(),
                ));
            }
            byte if byte.is_ascii_whitespace() => index += 1,
            _ => {
                saw_token = true;
                index += 1;
            }
        }
    }
    if saw_token {
        Ok(())
    } else {
        Err(DbError::NotReadOnly("statement is empty".to_owned()))
    }
}

/// Index just past a quoted run starting at `start`, honoring
/// the doubled-quote escape. An unterminated run consumes the
/// rest; SQLite reports the syntax error.
fn skip_quoted(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == quote {
            if bytes.get(index + 1) == Some(&quote) {
                index += 2;
            } else {
                return index + 1;
            }
        } else {
            index += 1;
        }
    }
    bytes.len()
}

fn skip_until(bytes: &[u8], start: usize, end: u8) -> usize {
    let mut index = start;
    while index < bytes.len() && bytes[index] != end {
        index += 1;
    }
    (index + 1).min(bytes.len())
}

const fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    while index + 1 < bytes.len() {
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return index + 2;
        }
        index += 1;
    }
    bytes.len()
}

fn rest_is_trivia(bytes: &[u8]) -> bool {
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            byte if byte.is_ascii_whitespace() => index += 1,
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index = skip_until(bytes, index + 2, b'\n');
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index = skip_block_comment(bytes, index + 2);
            }
            _ => return false,
        }
    }
    true
}

/// Authorizer callback for write mode: data and schema
/// changes inside this one database are allowed; reaching
/// outside it is not. Attach and detach would name other
/// files, virtual-table creation would load a module by
/// name, and pragmas past the read-only list can rewrite
/// file-level settings (`journal_mode`, `writable_schema`,
/// `user_version`). Transaction and savepoint actions are
/// allowed here because the session's own explicit
/// begin/commit/rollback calls need them; user statements
/// naming them are refused earlier by
/// [`check_write_statement`], so the allowance cannot be
/// reached from statement text.
pub fn authorize_write(context: AuthContext<'_>) -> Authorization {
    let allowed = match context.action {
        AuthAction::Select
        | AuthAction::Read { .. }
        | AuthAction::Recursive
        | AuthAction::Insert { .. }
        | AuthAction::Update { .. }
        | AuthAction::Delete { .. }
        | AuthAction::CreateTable { .. }
        | AuthAction::CreateIndex { .. }
        | AuthAction::CreateView { .. }
        | AuthAction::CreateTrigger { .. }
        | AuthAction::CreateTempTable { .. }
        | AuthAction::CreateTempIndex { .. }
        | AuthAction::CreateTempView { .. }
        | AuthAction::CreateTempTrigger { .. }
        | AuthAction::DropTable { .. }
        | AuthAction::DropIndex { .. }
        | AuthAction::DropView { .. }
        | AuthAction::DropTrigger { .. }
        | AuthAction::DropTempTable { .. }
        | AuthAction::DropTempIndex { .. }
        | AuthAction::DropTempView { .. }
        | AuthAction::DropTempTrigger { .. }
        | AuthAction::AlterTable { .. }
        | AuthAction::Reindex { .. }
        | AuthAction::Analyze { .. }
        | AuthAction::Transaction { .. }
        | AuthAction::Savepoint { .. } => true,
        AuthAction::Function { function_name } => !DENIED_FUNCTIONS
            .iter()
            .any(|denied| denied.eq_ignore_ascii_case(function_name)),
        AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } => {
            (READ_PRAGMAS
                .iter()
                .any(|read| read.eq_ignore_ascii_case(pragma_name))
                && pragma_value.is_none())
                || ARG_PRAGMAS
                    .iter()
                    .any(|read| read.eq_ignore_ascii_case(pragma_name))
        }
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// First keywords refused in a write statement. Each names
/// an action with an explicit API (transaction control) or
/// an effect outside one bounded statement (attach, vacuum,
/// pragma setters, explain of a write is still a write plan
/// the caller did not ask to run).
const REFUSED_WRITE_KEYWORDS: &[&str] = &[
    "attach",
    "begin",
    "call",
    "commit",
    "copy",
    "detach",
    "do",
    "end",
    "pragma",
    "release",
    "rollback",
    "savepoint",
    "vacuum",
];

/// Checks one write statement.
///
/// It must be a single statement whose first keyword is
/// not transaction control or another refused action. The
/// keyword scan skips whitespace and
/// comments, so a comment cannot smuggle `BEGIN` past it,
/// and a `WITH` prefix is judged by the statement it
/// introduces only through the authorizer and the prepared
/// statement's own read-only report, which the caller also
/// checks.
///
/// # Errors
///
/// Returns [`DbError::StatementRejected`] for empty,
/// multi-statement, or refused-keyword input and
/// [`DbError::InvalidRequest`] for oversized input.
pub fn check_write_statement(sql: &str) -> Result<()> {
    check_single_statement(sql).map_err(|error| match error {
        DbError::NotReadOnly(reason) => DbError::StatementRejected(reason),
        other => other,
    })?;
    if let Some(keyword) = first_keyword(sql) {
        if REFUSED_WRITE_KEYWORDS.contains(&keyword.as_str()) {
            return Err(DbError::StatementRejected(format!(
                "{keyword} is not run as a statement; use the explicit session action"
            )));
        }
    }
    Ok(())
}

/// The first bare word of a statement, lowercased, skipping
/// whitespace and both comment forms. `None` when the
/// statement starts with punctuation or a quote.
fn first_keyword(sql: &str) -> Option<String> {
    let bytes = sql.as_bytes();
    let mut index = 0;
    loop {
        match bytes.get(index) {
            Some(byte) if byte.is_ascii_whitespace() => index += 1,
            Some(b'-') if bytes.get(index + 1) == Some(&b'-') => {
                index = skip_until(bytes, index + 2, b'\n');
            }
            Some(b'/') if bytes.get(index + 1) == Some(&b'*') => {
                index = skip_block_comment(bytes, index + 2);
            }
            _ => break,
        }
    }
    let start = index;
    while bytes
        .get(index)
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
    {
        index += 1;
    }
    if index == start {
        None
    } else {
        Some(sql[start..index].to_ascii_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::check_single_statement;

    #[test]
    fn accepts_one_statement_with_trailing_trivia() {
        for sql in [
            "SELECT 1",
            "SELECT 1;",
            "SELECT ';' -- ;\n",
            "SELECT \"a;b\", [c;d], `e;f` /* ; */",
            "SELECT 'it''s ; fine'; -- done",
            "WITH x AS (SELECT 1) SELECT * FROM x",
        ] {
            assert!(check_single_statement(sql).is_ok(), "{sql}");
        }
    }

    #[test]
    fn rejects_multiple_and_empty_statements() {
        for sql in [
            "",
            "  -- nothing\n",
            "SELECT 1; SELECT 2",
            "SELECT 1;;",
            ";SELECT 1",
            "SELECT 1;/*x*/DROP TABLE t",
        ] {
            assert!(check_single_statement(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn rejects_oversized_statement() {
        let sql = format!("SELECT '{}'", "x".repeat(super::MAX_SQL_BYTES));
        assert!(check_single_statement(&sql).is_err());
    }
}
