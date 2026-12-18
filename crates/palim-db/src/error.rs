//! Errors returned by the database sessions.

use std::fmt;
use std::path::PathBuf;

/// A viewer failure. Messages are safe to show to the user: they
/// name the rejected input class, never file contents.
#[derive(Debug)]
pub enum DbError {
    /// The path does not exist or is not a regular file.
    NotAFile(PathBuf),
    /// The file does not start with the SQLite file header.
    NotSqlite(PathBuf),
    /// The statement is not a single read-only statement.
    NotReadOnly(String),
    /// The statement is not allowed in write mode: transaction
    /// control, attach, vacuum, and pragma statements are
    /// refused because each has an explicit API or no place
    /// in a bounded session.
    StatementRejected(String),
    /// A server database operation failed. The message is the
    /// server's, with credentials never included.
    Server(String),
    /// A caller-supplied bound was exceeded or invalid.
    InvalidRequest(String),
    /// The query exceeded its time budget and was interrupted.
    TimedOut,
    /// SQLite itself reported a failure.
    Sqlite(rusqlite::Error),
    /// Reading the file header failed.
    Io(std::io::Error),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAFile(path) => write!(f, "{} is not a file", path.display()),
            Self::NotSqlite(path) => {
                write!(f, "{} is not a SQLite database", path.display())
            }
            Self::NotReadOnly(reason) | Self::StatementRejected(reason) => {
                write!(f, "statement rejected: {reason}")
            }
            Self::Server(reason) => write!(f, "{reason}"),
            Self::InvalidRequest(reason) => write!(f, "invalid request: {reason}"),
            Self::TimedOut => write!(f, "query exceeded its time budget"),
            Self::Sqlite(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<std::io::Error> for DbError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// Viewer result type.
pub type Result<T> = std::result::Result<T, DbError>;
