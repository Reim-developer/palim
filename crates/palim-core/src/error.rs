use std::fmt;
use std::io;

/// Result type returned by Palim core operations.
pub type Result<T> = std::result::Result<T, Error>;

/// Errors returned by Palim core operations.
#[derive(Debug)]
pub enum Error {
    /// An underlying I/O operation failed.
    Io(io::Error),
    /// A byte position lies outside the document.
    InvalidPosition {
        /// The offending position.
        position: usize,
        /// The document length in bytes.
        length: usize,
    },
    /// A byte range is inverted or lies outside the document.
    InvalidRange {
        /// Range start in bytes.
        start: usize,
        /// Range end in bytes.
        end: usize,
        /// The document length in bytes.
        length: usize,
    },
    /// A byte position splits a multi-byte UTF-8 character.
    NotCharBoundary {
        /// The offending position.
        position: usize,
    },
    /// Materialized bytes are not valid UTF-8.
    InvalidUtf8,
    /// A value does not fit the journal record format.
    RecordTooLarge,
    /// The document contains characters the target encoding cannot
    /// represent; saving would lose them.
    Unmappable {
        /// Label of the target encoding.
        encoding: &'static str,
    },
    /// The document is untitled: it has no file to save to or
    /// reopen from until it is saved under a path.
    NoPath,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "I/O error: {error}"),
            Self::InvalidPosition { position, length } => {
                write!(
                    f,
                    "position {position} is outside document of {length} bytes"
                )
            }
            Self::InvalidRange { start, end, length } => {
                write!(
                    f,
                    "range {start}..{end} is invalid for document of {length} bytes"
                )
            }
            Self::NotCharBoundary { position } => {
                write!(f, "position {position} splits a UTF-8 character")
            }
            Self::InvalidUtf8 => write!(f, "document bytes are not valid UTF-8"),
            Self::RecordTooLarge => write!(f, "edit does not fit the journal record format"),
            Self::Unmappable { encoding } => {
                write!(
                    f,
                    "document contains characters {encoding} cannot represent"
                )
            }
            Self::NoPath => {
                write!(f, "document is untitled; save it under a path first")
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
