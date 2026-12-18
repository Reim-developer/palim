//! Cell values crossing to the frontend, always size-bounded.

use rusqlite::types::ValueRef;
use serde::{Deserialize, Serialize};

/// Largest text or blob preview carried in one cell. The true
/// byte length travels alongside, so truncation is never silent.
pub const MAX_CELL_BYTES: usize = 8 * 1024;

/// One cell of a result row.
///
/// Text and blob previews are truncated at [`MAX_CELL_BYTES`];
/// `bytes` is the untruncated length and `truncated` says
/// whether the preview is partial. A blob preview is lowercase
/// hex of its first bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cell {
    /// SQL NULL.
    Null,
    /// 64-bit integer.
    Integer {
        /// The value.
        value: i64,
    },
    /// 64-bit float. Non-finite values arrive as text, because
    /// JSON cannot carry them.
    Real {
        /// The value.
        value: f64,
    },
    /// Text, possibly truncated to a preview.
    Text {
        /// The preview, cut on a character boundary.
        value: String,
        /// Untruncated byte length.
        bytes: usize,
        /// Whether the preview is partial.
        truncated: bool,
    },
    /// Blob, previewed as hex.
    Blob {
        /// Hex preview of the first bytes.
        preview_hex: String,
        /// Untruncated byte length.
        bytes: usize,
        /// Whether the preview is partial.
        truncated: bool,
    },
}

impl Cell {
    /// Bytes this cell materializes in a page, preview plus a
    /// fixed allowance for the enum and vector slots, so a
    /// page byte budget bounds real memory and not just text.
    pub(crate) const fn materialized_len(&self) -> usize {
        const OVERHEAD: usize = 32;
        let payload = match self {
            Self::Null | Self::Integer { .. } | Self::Real { .. } => 8,
            Self::Text { value, .. } => value.len(),
            Self::Blob { preview_hex, .. } => preview_hex.len(),
        };
        payload + OVERHEAD
    }

    /// A text cell from an owned string, preview-truncated
    /// on a character boundary with the true length kept.
    pub(crate) fn text_preview(text: String) -> Self {
        let bytes = text.len();
        if bytes <= MAX_CELL_BYTES {
            return Self::Text {
                value: text,
                bytes,
                truncated: false,
            };
        }
        let mut end = MAX_CELL_BYTES;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        Self::Text {
            value: text[..end].to_owned(),
            bytes,
            truncated: true,
        }
    }

    /// A text cell from a bounded head of the value plus
    /// its true length, so a huge server value is never
    /// copied whole just to preview it. The head may end
    /// mid-character; the preview trims to a boundary.
    pub(crate) fn text_preview_head(head: &[u8], total: usize) -> Self {
        let text = String::from_utf8_lossy(&head[..head.len().min(MAX_CELL_BYTES)]);
        let mut end = text.len().min(MAX_CELL_BYTES);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        Self::Text {
            value: text[..end].to_owned(),
            bytes: total,
            truncated: total > end,
        }
    }

    /// A blob cell from a bounded head plus true length.
    pub(crate) fn blob_preview_head(head: &[u8], total: usize) -> Self {
        let preview = &head[..head.len().min(MAX_CELL_BYTES / 2)];
        let mut preview_hex = String::with_capacity(preview.len() * 2);
        for byte in preview {
            use std::fmt::Write as _;
            let _ = write!(preview_hex, "{byte:02x}");
        }
        Self::Blob {
            preview_hex,
            bytes: total,
            truncated: total > preview.len(),
        }
    }

    /// A real cell; non-finite values become text because
    /// JSON cannot carry them.
    pub(crate) fn real_or_text(value: f64) -> Self {
        if value.is_finite() {
            Self::Real { value }
        } else {
            Self::text_preview(value.to_string())
        }
    }

    pub(crate) fn from_ref(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(value) => Self::Integer { value },
            ValueRef::Real(value) if value.is_finite() => Self::Real { value },
            ValueRef::Real(value) => Self::Text {
                value: value.to_string(),
                bytes: value.to_string().len(),
                truncated: false,
            },
            ValueRef::Text(bytes) => {
                // Slice before the lossy conversion: a cell may
                // be megabytes (the length limit allows 4 MiB),
                // and copying it whole just to keep an 8 KiB
                // preview is the allocation this cap exists to
                // prevent. The preview may end mid-character or
                // mid-sequence; both are trimmed below.
                let preview = &bytes[..bytes.len().min(MAX_CELL_BYTES)];
                let text = String::from_utf8_lossy(preview);
                let mut end = text.len().min(MAX_CELL_BYTES);
                while end > 0 && !text.is_char_boundary(end) {
                    end -= 1;
                }
                Self::Text {
                    value: text[..end].to_owned(),
                    bytes: bytes.len(),
                    truncated: bytes.len() > preview.len() || text.len() > end,
                }
            }
            ValueRef::Blob(bytes) => {
                let preview = &bytes[..bytes.len().min(MAX_CELL_BYTES / 2)];
                let mut preview_hex = String::with_capacity(preview.len() * 2);
                for byte in preview {
                    use std::fmt::Write as _;
                    let _ = write!(preview_hex, "{byte:02x}");
                }
                Self::Blob {
                    preview_hex,
                    bytes: bytes.len(),
                    truncated: bytes.len() > preview.len(),
                }
            }
        }
    }
}

/// A value bound to a query parameter. Parameters are always
/// bound, never interpolated into the statement text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Param {
    /// SQL NULL.
    Null,
    /// 64-bit integer.
    Integer {
        /// The value.
        value: i64,
    },
    /// 64-bit float; must be finite.
    Real {
        /// The value.
        value: f64,
    },
    /// Text, at most [`MAX_CELL_BYTES`] bytes.
    Text {
        /// The value.
        value: String,
    },
}

impl Param {
    pub(crate) fn to_sql(&self) -> crate::Result<rusqlite::types::Value> {
        use rusqlite::types::Value;
        match self {
            Self::Null => Ok(Value::Null),
            Self::Integer { value } => Ok(Value::Integer(*value)),
            Self::Real { value } if value.is_finite() => Ok(Value::Real(*value)),
            Self::Real { .. } => Err(crate::DbError::InvalidRequest(
                "real parameter must be finite".to_owned(),
            )),
            Self::Text { value } if value.len() <= MAX_CELL_BYTES => Ok(Value::Text(value.clone())),
            Self::Text { .. } => Err(crate::DbError::InvalidRequest(format!(
                "text parameter exceeds {MAX_CELL_BYTES} bytes"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, MAX_CELL_BYTES};
    use rusqlite::types::ValueRef;

    #[test]
    fn long_text_is_truncated_on_a_boundary_and_says_so() {
        let text = "é".repeat(MAX_CELL_BYTES);
        let Cell::Text {
            value,
            bytes,
            truncated,
        } = Cell::from_ref(ValueRef::Text(text.as_bytes()))
        else {
            panic!("expected text cell");
        };
        assert!(truncated);
        assert_eq!(bytes, text.len());
        assert!(value.len() <= MAX_CELL_BYTES);
        assert!(value.chars().all(|c| c == 'é'));
    }

    #[test]
    fn blob_preview_is_hex_and_bounded() {
        let blob = vec![0xabu8; MAX_CELL_BYTES];
        let Cell::Blob {
            preview_hex,
            bytes,
            truncated,
        } = Cell::from_ref(ValueRef::Blob(&blob))
        else {
            panic!("expected blob cell");
        };
        assert!(truncated);
        assert_eq!(bytes, MAX_CELL_BYTES);
        assert_eq!(preview_hex.len(), MAX_CELL_BYTES);
        assert!(preview_hex.starts_with("abab"));
    }

    #[test]
    fn non_finite_real_becomes_text() {
        assert!(matches!(
            Cell::from_ref(ValueRef::Real(f64::INFINITY)),
            Cell::Text { .. }
        ));
    }
}
