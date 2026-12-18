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

fn pragma_allowed(name: &str, value: Option<&str>) -> bool {
    (value.is_none()
        && READ_PRAGMAS
            .iter()
            .any(|read| read.eq_ignore_ascii_case(name)))
        || ARG_PRAGMAS
            .iter()
            .any(|read| read.eq_ignore_ascii_case(name))
}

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
        } => pragma_allowed(pragma_name, pragma_value),
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// One lexical token. Strings and comments never produce
/// tokens, so a keyword inside them cannot be mistaken for
/// statement structure -- and a keyword hidden by comment
/// nesting cannot hide either: PostgreSQL block comments
/// nest, and this lexer nests with them.
///
/// A quoted identifier is its own token, decoded and
/// lowercased. It is never a keyword (`"delete"` names a
/// column), but followed by `(` it is a function call, and
/// `"set_config"(...)` must reach the stateful-function
/// check exactly as the unquoted spelling does.
#[derive(Clone, Debug, Eq, PartialEq)]
enum Token {
    Word(String),
    QuotedIdent(String),
    Semicolon,
    OpenParen,
    Other,
}

/// Tokenizes statement text. A byte-order mark is trivia
/// wherever it appears before a token (SQLite skips it, so
/// the guard must too, or a BOM before `BEGIN` would read
/// as punctuation and smuggle transaction control past the
/// first-keyword check). Dollar-quoted strings and
/// `E'...'` escape strings follow PostgreSQL rules, as do
/// `U&"..."` Unicode-escaped identifiers: the escapes are
/// decoded here, so `U&"set\005fconfig"` names the same
/// function the server would call.
fn tokenize(sql: &str) -> Vec<Token> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if bytes[index..].starts_with(&[0xef, 0xbb, 0xbf]) {
            index += 3;
            continue;
        }
        match byte {
            byte if byte.is_ascii_whitespace() => index += 1,
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index = skip_line_comment(bytes, index + 2);
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index = skip_block_comment(bytes, index + 2);
            }
            b'\'' => index = skip_quoted(bytes, index, b'\'', false),
            b'"' | b'`' => {
                let (name, end) = quoted_ident(bytes, index, byte);
                tokens.push(Token::QuotedIdent(name));
                index = end;
            }
            b'[' => {
                let end = skip_until(bytes, index + 1, b']');
                let name_end = if bytes.get(end - 1) == Some(&b']') && end > index + 1 {
                    end - 1
                } else {
                    end
                };
                let name = sql[index + 1..name_end].to_ascii_lowercase();
                tokens.push(Token::QuotedIdent(name));
                index = end;
            }
            b';' => {
                tokens.push(Token::Semicolon);
                index += 1;
            }
            b'(' => {
                tokens.push(Token::OpenParen);
                index += 1;
            }
            b'$' => {
                if let Some(end) = dollar_quote_end(bytes, index) {
                    index = end;
                } else {
                    tokens.push(Token::Other);
                    index += 1;
                }
            }
            byte if byte.is_ascii_alphabetic() || byte == b'_' || byte >= 0x80 => {
                let start = index;
                while bytes.get(index).is_some_and(|b| {
                    b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$' || *b >= 0x80
                }) {
                    index += 1;
                }
                let word = sql[start..index].to_ascii_lowercase();
                /* U&"..." is a Unicode-escaped identifier and
                 * U&'...' a Unicode-escaped string; either may
                 * carry a UESCAPE clause naming its escape
                 * character. The identifier is decoded, so an
                 * escaped spelling of a stateful function is
                 * recognized as that function. */
                if word == "u"
                    && bytes.get(index) == Some(&b'&')
                    && matches!(bytes.get(index + 1), Some(b'"' | b'\''))
                {
                    let quote = bytes[index + 1];
                    let (decoded, end) = unicode_quoted(bytes, index + 1, quote);
                    if quote == b'"' {
                        tokens.push(Token::QuotedIdent(decoded.to_ascii_lowercase()));
                    }
                    index = end;
                /* E'...' is an escape string: a backslash
                 * escapes the next byte, including a quote.
                 * B'...', X'...', and N'...' are plain quoted
                 * runs. */
                } else if matches!(word.as_str(), "e" | "b" | "x" | "n")
                    && bytes.get(index) == Some(&b'\'')
                {
                    index = skip_quoted(bytes, index, b'\'', word == "e");
                } else {
                    tokens.push(Token::Word(word));
                }
            }
            _ => {
                tokens.push(Token::Other);
                index += 1;
            }
        }
    }
    tokens
}

/// Index just past a dollar-quoted string starting at
/// `start` (`$$...$$`, `$tag$...$tag$`), or `None` when the
/// `$` is a parameter placeholder (`$1`) or an operator.
fn dollar_quote_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while bytes
        .get(index)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        index += 1;
    }
    if bytes.get(index) != Some(&b'$') {
        return None;
    }
    /* A tag cannot start with a digit; `$1$` is a parameter
     * followed by an operator, not a quote. */
    if bytes.get(start + 1).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let tag = &bytes[start..=index];
    let body = index + 1;
    let mut scan = body;
    while scan + tag.len() <= bytes.len() {
        if &bytes[scan..scan + tag.len()] == tag {
            return Some(scan + tag.len());
        }
        scan += 1;
    }
    Some(bytes.len())
}

/// Index just past a quoted run starting at `start`,
/// honoring the doubled-quote escape and, for escape
/// strings, backslash escapes. An unterminated run consumes
/// the rest; the engine reports the syntax error.
fn skip_quoted(bytes: &[u8], start: usize, quote: u8, escapes: bool) -> usize {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if escapes => index += 2,
            byte if byte == quote => {
                if bytes.get(index + 1) == Some(&quote) {
                    index += 2;
                } else {
                    return index + 1;
                }
            }
            _ => index += 1,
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

/// Index of the end of a `--` comment whose opening dashes
/// end at `start`. PostgreSQL ends the comment at a carriage
/// return as well as a line feed, so this lexer does too:
/// ending only at `\n` would read code after a bare `\r` as
/// comment while the server executes it.
const fn skip_line_comment(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    while index < bytes.len() && bytes[index] != b'\n' && bytes[index] != b'\r' {
        index += 1;
    }
    index
}

/// The decoded, lowercased name of a quoted identifier
/// starting at `start`, and the index just past it. A
/// doubled quote inside is one literal quote. An
/// unterminated identifier consumes the rest; the engine
/// reports the syntax error.
fn quoted_ident(bytes: &[u8], start: usize, quote: u8) -> (String, usize) {
    let (raw, end) = quoted_raw(bytes, start, quote);
    (raw.to_ascii_lowercase(), end)
}

/// The contents of a quoted run starting at `start` with
/// doubled quotes collapsed, and the index just past the
/// closing quote (or the end of input when unterminated).
fn quoted_raw(bytes: &[u8], start: usize, quote: u8) -> (String, usize) {
    let mut raw = Vec::new();
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == quote {
            if bytes.get(index + 1) == Some(&quote) {
                raw.push(quote);
                index += 2;
            } else {
                return (String::from_utf8_lossy(&raw).into_owned(), index + 1);
            }
        } else {
            raw.push(bytes[index]);
            index += 1;
        }
    }
    (String::from_utf8_lossy(&raw).into_owned(), bytes.len())
}

/// Decodes a `U&"..."` identifier or `U&'...'` string whose
/// quote is at `start`, including its optional
/// `UESCAPE 'x'` clause, and returns the decoded text and
/// the index just past the whole form. Consuming the
/// clause matters: left in the token stream, its `UESCAPE`
/// word would sit between the identifier and a following
/// `(`, hiding the call.
fn unicode_quoted(bytes: &[u8], start: usize, quote: u8) -> (String, usize) {
    let (raw, end) = quoted_raw(bytes, start, quote);
    let (escape, end) = unicode_escape_clause(bytes, end).unwrap_or(('\\', end));
    (decode_unicode_escapes(&raw, escape), end)
}

/// The escape character named by a `UESCAPE 'x'` clause
/// starting at or after `start` (trivia may intervene), and
/// the index just past it, or `None` when no well-formed
/// clause follows.
fn unicode_escape_clause(bytes: &[u8], start: usize) -> Option<(char, usize)> {
    let mut index = skip_trivia(bytes, start);
    let word = bytes.get(index..index + 7)?;
    if !word.eq_ignore_ascii_case(b"uescape") {
        return None;
    }
    index += 7;
    if bytes
        .get(index)
        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$' || *b >= 0x80)
    {
        return None;
    }
    index = skip_trivia(bytes, index);
    if bytes.get(index) != Some(&b'\'') {
        return None;
    }
    let (raw, end) = quoted_raw(bytes, index, b'\'');
    let mut chars = raw.chars();
    let escape = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some((escape, end))
}

/// Index just past whitespace, byte-order marks, and
/// comments starting at `start`.
fn skip_trivia(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    loop {
        if bytes[index..].starts_with(&[0xef, 0xbb, 0xbf]) {
            index += 3;
        } else if bytes.get(index).is_some_and(u8::is_ascii_whitespace) {
            index += 1;
        } else if bytes.get(index) == Some(&b'-') && bytes.get(index + 1) == Some(&b'-') {
            index = skip_line_comment(bytes, index + 2);
        } else if bytes.get(index) == Some(&b'/') && bytes.get(index + 1) == Some(&b'*') {
            index = skip_block_comment(bytes, index + 2);
        } else {
            return index;
        }
    }
}

/// Decodes Unicode escapes in `raw`: `escape` plus four hex
/// digits, `escape` plus `+` and six hex digits, and a
/// doubled escape for the escape character itself. A
/// malformed escape is kept literally; the engine rejects
/// it, so no spelling is invented here.
fn decode_unicode_escapes(raw: &str, escape: char) -> String {
    let mut decoded = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(char) = chars.next() {
        if char != escape {
            decoded.push(char);
            continue;
        }
        match chars.peek() {
            Some(next) if *next == escape => {
                chars.next();
                decoded.push(escape);
            }
            Some('+') => {
                chars.next();
                push_codepoint(&mut decoded, &mut chars, 6, escape, true);
            }
            Some(next) if next.is_ascii_hexdigit() => {
                push_codepoint(&mut decoded, &mut chars, 4, escape, false);
            }
            _ => decoded.push(escape),
        }
    }
    decoded
}

fn push_codepoint(
    decoded: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    digits: usize,
    escape: char,
    plus: bool,
) {
    let mut text = String::new();
    while text.len() < digits {
        match chars.peek() {
            Some(next) if next.is_ascii_hexdigit() => {
                text.push(*next);
                chars.next();
            }
            _ => break,
        }
    }
    let codepoint = u32::from_str_radix(&text, 16)
        .ok()
        .filter(|_| text.len() == digits)
        .and_then(char::from_u32);
    if let Some(char) = codepoint {
        decoded.push(char);
    } else {
        decoded.push(escape);
        if plus {
            decoded.push('+');
        }
        decoded.push_str(&text);
    }
}

/// Index just past a block comment whose opening `/*` ends
/// at `start`. Comments nest (PostgreSQL rules; SQLite
/// treats the inner `/*` as text, which only makes this
/// lexer stricter there, never looser): `/* /* */ BEGIN */`
/// is one comment to PostgreSQL, and a lexer that stopped
/// at the first `*/` would see `BEGIN` as a keyword the
/// server never runs -- or, reversed, miss one it does.
const fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut depth = 1_usize;
    let mut index = start;
    while index + 1 < bytes.len() {
        if bytes[index] == b'/' && bytes[index + 1] == b'*' {
            depth += 1;
            index += 2;
        } else if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            depth -= 1;
            if depth == 0 {
                return index + 2;
            }
            index += 2;
        } else {
            index += 1;
        }
    }
    bytes.len()
}

fn words(tokens: &[Token]) -> impl Iterator<Item = &str> {
    tokens.iter().filter_map(|token| match token {
        Token::Word(word) => Some(word.as_str()),
        _ => None,
    })
}

fn first_word(tokens: &[Token]) -> Option<&str> {
    words(tokens).next()
}

/// Whether the tokens form `CREATE [TEMP|TEMPORARY] TRIGGER`,
/// whose body legitimately contains semicolons between its
/// `BEGIN` and `END`.
fn is_create_trigger(tokens: &[Token]) -> bool {
    let mut words = words(tokens);
    if words.next() != Some("create") {
        return false;
    }
    match words.next() {
        Some("trigger") => true,
        Some("temp" | "temporary") => words.next() == Some("trigger"),
        _ => false,
    }
}

/// Rejects empty, oversized, and multi-statement input.
///
/// Semicolons inside string literals, quoted
/// identifiers, dollar quotes, and comments do not split
/// statements; one trailing semicolon is accepted. A
/// `CREATE TRIGGER` body may contain semicolons between
/// `BEGIN` and its matching `END` (nested `CASE` counted),
/// but nothing may follow that `END` but the trailing
/// semicolon.
///
/// # Errors
///
/// Returns [`DbError::NotReadOnly`] for empty or
/// multi-statement input and [`DbError::InvalidRequest`]
/// for oversized input.
pub fn check_single_statement(sql: &str) -> Result<()> {
    check_sql_size(sql)?;
    check_single_tokens(&tokenize(sql))
}

/// Refuses oversized input by byte length alone. Every
/// check runs this before tokenizing: tokenizing first
/// would let a multi-megabyte statement spend the memory
/// and time the cap exists to save, and only then be
/// refused for its size.
fn check_sql_size(sql: &str) -> Result<()> {
    if sql.len() > MAX_SQL_BYTES {
        return Err(DbError::InvalidRequest(format!(
            "statement exceeds {MAX_SQL_BYTES} bytes"
        )));
    }
    Ok(())
}

fn check_single_tokens(tokens: &[Token]) -> Result<()> {
    if !tokens.iter().any(|token| *token != Token::Semicolon) {
        return Err(DbError::NotReadOnly("statement is empty".to_owned()));
    }
    let trigger = is_create_trigger(tokens);
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Word(word) if trigger && (word == "begin" || word == "case") => depth += 1,
            Token::Word(word) if trigger && word == "end" => {
                depth = depth.saturating_sub(1);
            }
            Token::Semicolon => {
                let trailing = index + 1 == tokens.len();
                if !trailing && (!trigger || depth == 0) {
                    return Err(DbError::NotReadOnly(
                        "only one statement at a time".to_owned(),
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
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
        } => pragma_allowed(pragma_name, pragma_value),
        _ => false,
    };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Functions that change session state or reach outside the
/// database when called, in any statement class. A read
/// statement calling `set_config('default_transaction_
/// read_only', 'off', false)` is a write in waiting, and
/// `set_config('statement_timeout', '0', false)` removes
/// the time budget; neither runs here.
const STATEFUL_FUNCTIONS: &[&str] = &[
    "dblink",
    "dblink_cancel_query",
    "dblink_connect",
    "dblink_connect_u",
    "dblink_disconnect",
    "dblink_error_message",
    "dblink_exec",
    "dblink_get_notify",
    "dblink_get_result",
    "dblink_is_busy",
    "dblink_send_query",
    "lo_create",
    "lo_export",
    "lo_from_bytea",
    "lo_import",
    "lo_put",
    "lo_truncate",
    "lo_truncate64",
    "lo_unlink",
    "nextval",
    "pg_advisory_lock",
    "pg_advisory_lock_shared",
    "pg_advisory_unlock",
    "pg_advisory_unlock_all",
    "pg_advisory_unlock_shared",
    "pg_advisory_xact_lock",
    "pg_advisory_xact_lock_shared",
    "pg_backup_start",
    "pg_backup_stop",
    "pg_cancel_backend",
    "pg_copy_logical_replication_slot",
    "pg_create_logical_replication_slot",
    "pg_create_physical_replication_slot",
    "pg_create_restore_point",
    "pg_drop_replication_slot",
    "pg_export_snapshot",
    "pg_import_system_collations",
    "pg_logical_emit_message",
    "pg_logical_slot_get_binary_changes",
    "pg_logical_slot_get_changes",
    "pg_logical_slot_peek_binary_changes",
    "pg_logical_slot_peek_changes",
    "pg_ls_dir",
    "pg_ls_logdir",
    "pg_ls_waldir",
    "pg_notify",
    "pg_promote",
    "pg_read_binary_file",
    "pg_read_file",
    "pg_reload_conf",
    "pg_replication_origin_advance",
    "pg_replication_origin_create",
    "pg_replication_origin_drop",
    "pg_replication_origin_session_reset",
    "pg_replication_origin_session_setup",
    "pg_replication_origin_xact_reset",
    "pg_replication_origin_xact_setup",
    "pg_replication_slot_advance",
    "pg_rotate_logfile",
    "pg_sleep",
    "pg_sleep_for",
    "pg_sleep_until",
    "pg_stat_file",
    "pg_stat_reset",
    "pg_stat_reset_shared",
    "pg_stat_reset_single_function_counters",
    "pg_stat_reset_single_table_counters",
    "pg_stat_reset_slru",
    "pg_switch_wal",
    "pg_terminate_backend",
    "pg_try_advisory_lock",
    "pg_try_advisory_lock_shared",
    "pg_try_advisory_xact_lock",
    "pg_try_advisory_xact_lock_shared",
    "pg_wal_replay_pause",
    "pg_wal_replay_resume",
    "set_config",
    "setseed",
    "setval",
];

/// The name of a stateful function this statement calls,
/// in any spelling the engine would resolve to it: bare,
/// schema-qualified, quoted (`"set_config"`, `` `pg_sleep` ``,
/// `[nextval]`), or Unicode-escaped (`U&"set\005fconfig"`).
/// Quoting a name does not change what calling it does.
fn calls_stateful_function(tokens: &[Token]) -> Option<&str> {
    tokens.windows(2).find_map(|pair| match pair {
        [Token::Word(name) | Token::QuotedIdent(name), Token::OpenParen]
            if STATEFUL_FUNCTIONS.contains(&name.as_str()) =>
        {
            Some(name.as_str())
        }
        _ => None,
    })
}

/// Words that make a statement a write, a schema change, or
/// session control wherever they appear outside strings and
/// quoted identifiers. Scanning the whole statement, not
/// only its first word, is what catches a data-modifying
/// CTE (`WITH x AS (DELETE ... RETURNING *) SELECT ...`)
/// and `EXPLAIN DELETE`. `replace` is judged separately:
/// `replace(a, b, c)` is a read function, `REPLACE INTO`
/// is a write. `analyze` covers `EXPLAIN ANALYZE`, which
/// executes the statement it explains.
const WRITE_WORDS: &[&str] = &[
    "alter",
    "analyze",
    "attach",
    "begin",
    "call",
    "checkpoint",
    "cluster",
    "commit",
    "copy",
    "create",
    "delete",
    "detach",
    "discard",
    "do",
    "drop",
    "grant",
    "insert",
    "into",
    "listen",
    "lock",
    "merge",
    "notify",
    "pragma",
    "refresh",
    "reindex",
    "release",
    "reset",
    "revoke",
    "rollback",
    "savepoint",
    "set",
    "truncate",
    "unlisten",
    "update",
    "vacuum",
];

/// Checks one read statement.
///
/// A single `SELECT`, `WITH` over reads, `TABLE`,
/// `VALUES`, `SHOW`, `EXPLAIN` of a read, or a read
/// `PRAGMA` (the SQLite authorizer still decides which
/// pragmas). Anything that writes, changes
/// the schema, controls a transaction, sets session state,
/// or locks rows for update is refused before it reaches
/// the engine; the server-side read-only transaction and
/// the SQLite authorizer remain as independent layers.
///
/// # Errors
///
/// Returns [`DbError::NotReadOnly`] for anything that is
/// not one read statement and [`DbError::InvalidRequest`]
/// for oversized input.
pub fn check_read_statement(sql: &str) -> Result<()> {
    check_sql_size(sql)?;
    let tokens = tokenize(sql);
    check_single_tokens(&tokens)?;
    let first = first_word(&tokens).unwrap_or_default();
    if !matches!(
        first,
        "select" | "with" | "table" | "values" | "show" | "explain" | "pragma"
    ) {
        return Err(DbError::NotReadOnly(format!(
            "{first} is not a read statement; run writes through the explicit write action"
        )));
    }
    if let Some(function) = calls_stateful_function(&tokens) {
        return Err(DbError::NotReadOnly(format!(
            "{function}() changes session or server state and does not run in a query"
        )));
    }
    /* PRAGMA is judged by the authorizer, which knows the
     * read-only list; the word scan would refuse it for
     * naming itself. */
    if first != "pragma" {
        for (index, token) in tokens.iter().enumerate() {
            let Token::Word(word) = token else { continue };
            let write = WRITE_WORDS.contains(&word.as_str())
                || (word == "replace" && tokens.get(index + 1) != Some(&Token::OpenParen));
            if write {
                return Err(DbError::NotReadOnly(format!(
                    "{word} does not run in a read-only query"
                )));
            }
            /* Row locks are writes in effect: FOR UPDATE,
             * FOR NO KEY UPDATE, FOR SHARE, FOR KEY SHARE. */
            if word == "for"
                && words(&tokens[index + 1..])
                    .take(3)
                    .any(|next| matches!(next, "update" | "share"))
            {
                return Err(DbError::NotReadOnly(
                    "locking reads do not run in a read-only query".to_owned(),
                ));
            }
        }
    }
    Ok(())
}

/// First words a write statement may start with. Reads
/// (`SELECT`, `SHOW`, `EXPLAIN`, `TABLE`, `VALUES`),
/// session control (`SET`, `RESET`), transaction control,
/// and maintenance (`VACUUM`, `REINDEX`, `ANALYZE`) are
/// absent on purpose: each has, or deliberately lacks, an
/// explicit action, and none runs disguised as a write.
/// `WITH` is judged by the write it introduces.
const WRITE_FIRST_WORDS: &[&str] = &[
    "alter", "comment", "create", "delete", "drop", "grant", "insert", "merge", "refresh",
    "replace", "revoke", "security", "truncate", "update", "with",
];

/// Checks one write statement.
///
/// A single statement that actually writes. Transaction control, attach, vacuum,
/// pragma, explain, and reads are refused; transactions
/// begin, commit, and roll back only through explicit API
/// calls, never as a side effect of statement text.
///
/// # Errors
///
/// Returns [`DbError::StatementRejected`] for empty,
/// multi-statement, read, or refused-class input and
/// [`DbError::InvalidRequest`] for oversized input.
pub fn check_write_statement(sql: &str) -> Result<()> {
    check_sql_size(sql)?;
    let tokens = tokenize(sql);
    check_single_tokens(&tokens).map_err(|error| match error {
        DbError::NotReadOnly(reason) => DbError::StatementRejected(reason),
        other => other,
    })?;
    let first = first_word(&tokens).unwrap_or_default();
    if !WRITE_FIRST_WORDS.contains(&first) {
        return Err(DbError::StatementRejected(format!(
            "{first} is not a write statement; use the explicit session action for it"
        )));
    }
    if let Some(function) = calls_stateful_function(&tokens) {
        return Err(DbError::StatementRejected(format!(
            "{function}() changes session or server state and does not run as a statement"
        )));
    }
    if first == "with" {
        let writes = tokens.iter().enumerate().any(|(index, token)| {
            matches!(token, Token::Word(word)
                if matches!(word.as_str(), "insert" | "update" | "delete" | "merge")
                    || (word == "replace"
                        && tokens.get(index + 1) != Some(&Token::OpenParen)))
        });
        if !writes {
            return Err(DbError::StatementRejected(
                "statement does not write; run it as a query".to_owned(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{check_read_statement, check_single_statement, check_write_statement};

    #[test]
    fn accepts_one_statement_with_trailing_trivia() {
        for sql in [
            "SELECT 1",
            "SELECT 1;",
            "SELECT ';' -- ;\n",
            "SELECT \"a;b\", [c;d], `e;f` /* ; */",
            "SELECT 'it''s ; fine'; -- done",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "SELECT $$a;b$$, $tag$x;y$tag$",
            "SELECT E'it\\';s'",
            /* Nested comment: one comment to PostgreSQL. */
            "SELECT /* /* */ 1 */ 2",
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
            /* The nested comment ends at the second close;
             * what follows is a second statement. */
            "SELECT 1; /* /* */ x */ DELETE FROM t",
        ] {
            assert!(check_single_statement(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn rejects_oversized_statement() {
        let sql = format!("SELECT '{}'", "x".repeat(super::MAX_SQL_BYTES));
        assert!(check_single_statement(&sql).is_err());
    }

    #[test]
    fn read_statements_cannot_write_or_set_state() {
        for sql in [
            "SELECT 1",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "TABLE notes",
            "VALUES (1)",
            "SHOW server_version",
            "EXPLAIN SELECT 1",
            "SELECT replace(name, 'a', 'b') FROM notes",
            "SELECT 'delete from t'",
            "SELECT \"delete\" FROM notes",
            "PRAGMA table_info(notes)",
        ] {
            assert!(check_read_statement(sql).is_ok(), "{sql}");
        }
        for sql in [
            "DELETE FROM notes",
            "SET default_transaction_read_only = off",
            "SELECT set_config('default_transaction_read_only', 'off', false)",
            "SELECT set_config('statement_timeout', '0', false)",
            "SET TRANSACTION READ WRITE",
            "BEGIN",
            "CREATE TABLE t (id int)",
            "WITH x AS (DELETE FROM notes RETURNING *) SELECT * FROM x",
            "EXPLAIN DELETE FROM notes",
            "EXPLAIN ANALYZE SELECT 1",
            "SELECT * INTO backup FROM notes",
            "SELECT * FROM notes FOR UPDATE",
            "SELECT nextval('notes_id_seq')",
            /* Nested comment desync: the server sees one
             * comment then BEGIN; so does this guard. */
            "/* /* */ x */ BEGIN",
            "\u{feff}\u{feff}DELETE FROM notes",
        ] {
            assert!(check_read_statement(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn write_statements_must_actually_write() {
        for sql in [
            "INSERT INTO notes VALUES (1)",
            "UPDATE notes SET body = 'x'",
            "DELETE FROM notes",
            "WITH x AS (SELECT 1) INSERT INTO notes SELECT * FROM x",
            "CREATE TABLE notes (id integer)",
            "CREATE TRIGGER trg AFTER INSERT ON notes BEGIN \
             UPDATE notes SET body = 'x'; SELECT 1; END",
            "CREATE TEMP TRIGGER trg AFTER INSERT ON notes BEGIN \
             SELECT CASE WHEN 1 THEN 2 END; END;",
            "\u{feff}INSERT INTO notes VALUES (1)",
        ] {
            assert!(check_write_statement(sql).is_ok(), "{sql}");
        }
        for sql in [
            "SELECT 1",
            "SHOW server_version",
            "SET statement_timeout = 0",
            "EXPLAIN DELETE FROM notes",
            "EXPLAIN INSERT INTO notes VALUES (1)",
            "BEGIN IMMEDIATE",
            "\u{feff}\u{feff}BEGIN IMMEDIATE",
            "/* /* */ x */ BEGIN",
            "COMMIT",
            "PRAGMA journal_mode = WAL",
            "VACUUM",
            "REINDEX",
            "ANALYZE",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "UPDATE notes SET body = set_config('statement_timeout', '0', false)",
            /* A trigger body does not smuggle a second
             * statement past its END. */
            "CREATE TRIGGER trg AFTER INSERT ON notes BEGIN \
             SELECT 1; END; DELETE FROM notes",
        ] {
            assert!(check_write_statement(sql).is_err(), "{sql}");
        }
    }
}
