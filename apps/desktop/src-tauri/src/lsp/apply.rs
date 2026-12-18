use palim_core::{Document, Edit};

use super::types::LspTextEdit;

/// Byte offset of an LSP position in the document's current
/// text. A column past the line's UTF-16 length is refused,
/// not clamped: it means the edit was computed against
/// different text, and guessing would edit the wrong span.
fn byte_offset(document: &mut Document, line: usize, column: usize) -> Result<usize, String> {
    let range = document.table().line_range(line).ok_or_else(|| {
        format!(
            "edit line {} is outside the document",
            line.saturating_add(1)
        )
    })?;
    let text = document
        .table()
        .text_range(range.clone())
        .map_err(|error| error.to_string())?;
    let mut units = 0_usize;
    for (index, ch) in text.char_indices() {
        if units == column {
            return Ok(range.start + index);
        }
        if units > column {
            break;
        }
        units += ch.len_utf16();
    }
    if units == column {
        return Ok(range.start + text.len());
    }
    Err(format!(
        "edit column {column} is outside line {}",
        line.saturating_add(1)
    ))
}

/// Validates one file's edits against the document's current
/// text and returns them as one transaction, in application
/// order. Nothing is applied here, so a caller applying to
/// several files can prepare every file before touching any.
///
/// Edits apply from the end of the document backwards, so
/// each position still means what the server meant after the
/// edits after it have landed. Overlapping edits are
/// refused; adjacent edits and same-position inserts keep
/// the server's order.
pub fn prepare_edits(
    document: &mut Document,
    edits: &[LspTextEdit],
) -> Result<(Vec<Edit>, usize), String> {
    let mut spans: Vec<(usize, usize, &LspTextEdit)> = Vec::with_capacity(edits.len());
    for edit in edits {
        let start = byte_offset(document, edit.line, edit.column)?;
        let end = byte_offset(document, edit.end_line, edit.end_column)?;
        if end < start {
            return Err("edit range runs backwards".to_owned());
        }
        spans.push((start, end, edit));
    }
    let mut ordered: Vec<usize> = (0..spans.len()).collect();
    ordered.sort_by_key(|index| spans[*index].0);
    for pair in ordered.windows(2) {
        let (first, second) = (spans[pair[0]], spans[pair[1]]);
        if second.0 < first.1 {
            return Err("language server edits overlap; refused".to_owned());
        }
    }
    /* Backwards, and for same-position inserts the later
     * edit lands first so the final text reads in the
     * server's order. */
    ordered.sort_by(|a, b| spans[*b].0.cmp(&spans[*a].0).then(b.cmp(a)));
    let mut transaction = Vec::new();
    let mut applied = 0_usize;
    for index in ordered {
        let (start, end, edit) = spans[index];
        if start == end && edit.new_text.is_empty() {
            continue;
        }
        let replaced = document
            .table()
            .text_range(start..end)
            .map_err(|error| error.to_string())?;
        if replaced == edit.new_text {
            continue;
        }
        applied += 1;
        if start < end {
            transaction.push(Edit::Delete {
                position: start,
                text: replaced,
            });
        }
        if !edit.new_text.is_empty() {
            transaction.push(Edit::Insert {
                position: start,
                text: edit.new_text.clone(),
            });
        }
    }
    if !document.table().validate_transaction(&transaction) {
        return Err("language server edit does not apply to the current text".to_owned());
    }
    Ok((transaction, applied))
}
