use palim_core::{LineEnding, TailPoll, TextEncoding};
use serde::Serialize;
use tauri::State;

use crate::state::{ensure_text, lsp_sync_async, stats, with_document, EditorState, Stats};

/// One search match, located for the frontend result list.
#[derive(Serialize)]
pub struct FindMatch {
    line: usize,
    column: usize,
    offset: usize,
}

/// Matches returned per search; the panel reports truncation.
const FIND_LIMIT: usize = 1000;

/// Capped matches plus the true total.
#[derive(Serialize)]
pub struct FindResult {
    matches: Vec<FindMatch>,
    total: usize,
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn find(state: State<'_, EditorState>, id: u64, query: &str) -> Result<FindResult, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        let document = &mut open.document;
        let offsets = document.table().find_all(query);
        let total = offsets.len();
        let mut matches = Vec::new();
        for offset in offsets.into_iter().take(FIND_LIMIT) {
            let low = document.table().line_at_offset(offset);
            let line_start = document.table().line_start(low).unwrap_or(0);
            let column = document
                .table()
                .text_range(line_start..offset)
                .map_or(0, |text| text.chars().count());
            matches.push(FindMatch {
                line: low,
                column,
                offset,
            });
        }
        Ok(FindResult { matches, total })
    })
}

/// Changes the document encoding. Mode `convert` keeps the text
/// and re-encodes on save; mode `reopen` re-reads the file bytes
/// under the new encoding, discarding unsaved edits.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn set_encoding(
    state: State<'_, EditorState>,
    id: u64,
    encoding: &str,
    mode: &str,
) -> Result<Stats, String> {
    let encoding =
        TextEncoding::from_label(encoding).ok_or_else(|| format!("unknown encoding {encoding}"))?;
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        match mode {
            "convert" => open.document.set_encoding(encoding),
            "reopen" => open
                .document
                .reopen_with_encoding(encoding)
                .map_err(|error| error.to_string())?,
            other => return Err(format!("unknown encoding mode {other}")),
        }
        Ok(stats(id, open))
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

/// Converts line endings on the next save.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn set_line_ending(
    state: State<'_, EditorState>,
    id: u64,
    line_ending: &str,
) -> Result<Stats, String> {
    let line_ending = LineEnding::from_label(line_ending)
        .ok_or_else(|| format!("unknown line ending {line_ending}"))?;
    with_document(&state, id, |open| {
        ensure_text(open)?;
        open.document.set_line_ending(line_ending);
        Ok(stats(id, open))
    })
}

/// Replace-all outcome: new statistics plus the replacement count.
#[derive(Serialize)]
pub struct ReplaceResult {
    stats: Stats,
    replaced: usize,
}

/// Replaces every occurrence of `query` as one undo step.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn replace_all(
    state: State<'_, EditorState>,
    id: u64,
    query: &str,
    replacement: &str,
) -> Result<ReplaceResult, String> {
    let result = with_document(&state, id, |open| {
        ensure_text(open)?;
        open.filter = None;
        let replaced = open
            .document
            .replace_all(query, replacement)
            .map_err(|error| error.to_string())?;
        Ok(ReplaceResult {
            stats: stats(id, open),
            replaced,
        })
    });
    if result.is_ok() {
        lsp_sync_async(&state, id);
    }
    result
}

/// Filter outcome: matching-line count.
#[derive(Serialize)]
pub struct FilterResult {
    total: usize,
}

/// One filtered row: original line number plus its text.
#[derive(Serialize)]
pub struct FilteredLine {
    line: usize,
    text: String,
}

/// Caches a line filter for a document, or clears it with a null
/// or empty query. The matching index stays in Rust.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn set_filter(
    state: State<'_, EditorState>,
    id: u64,
    query: Option<String>,
) -> Result<FilterResult, String> {
    with_document(&state, id, |open| {
        match query.filter(|query| !query.is_empty()) {
            None => {
                open.filter = None;
                Ok(FilterResult {
                    total: if open.image.is_some() {
                        0
                    } else {
                        open.document.table().line_count()
                    },
                })
            }
            Some(query) => {
                ensure_text(open)?;
                let lines = open.document.table().matching_lines(&query);
                let total = lines.len();
                open.filter = Some((query, lines));
                Ok(FilterResult { total })
            }
        }
    })
}

/// Filtered rows `[start_row, start_row + count)` for the
/// virtual-scroll window.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn get_filtered_lines(
    state: State<'_, EditorState>,
    id: u64,
    start_row: usize,
    count: usize,
) -> Result<Vec<FilteredLine>, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        let Some((_, lines)) = &open.filter else {
            return Ok(Vec::new());
        };
        let wanted: Vec<usize> = lines
            .iter()
            .skip(start_row)
            .take(count)
            .map(|line| *line as usize)
            .collect();
        let mut rows = Vec::with_capacity(wanted.len());
        for line in wanted {
            rows.push(FilteredLine {
                line,
                text: open
                    .document
                    .table()
                    .line_text(line)
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default(),
            });
        }
        Ok(rows)
    })
}

/// Filter row of an original line, or null when filtered out.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn row_of_line(
    state: State<'_, EditorState>,
    id: u64,
    line: usize,
) -> Result<Option<usize>, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        Ok(match &open.filter {
            None => Some(line),
            Some((_, lines)) => u32::try_from(line)
                .ok()
                .and_then(|line| lines.binary_search(&line).ok()),
        })
    })
}

/// Tail-follow poll outcome for the frontend.
#[derive(Serialize)]
pub struct TailPollDto {
    outcome: String,
    stats: Stats,
    appended_lines: usize,
    filter_total: Option<usize>,
}

/// Folds externally appended bytes into the document and extends
/// an active filter over just the new lines.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub fn poll_tail(state: State<'_, EditorState>, id: u64) -> Result<TailPollDto, String> {
    with_document(&state, id, |open| {
        ensure_text(open)?;
        let old_lines = open.document.table().line_count();
        let poll = open
            .document
            .poll_external_append()
            .map_err(|error| error.to_string())?;
        let (outcome, appended_lines) = match poll {
            TailPoll::Unchanged => ("unchanged", 0),
            TailPoll::Changed => ("changed", 0),
            TailPoll::Appended { lines, .. } => {
                if let Some((query, matched)) = &mut open.filter {
                    /* The previously last line may have been
                     * completed by the append; recheck from it.
                     * Drop a stale entry for it first. */
                    let from = old_lines.saturating_sub(1);
                    while matched.last().is_some_and(|line| *line as usize >= from) {
                        matched.pop();
                    }
                    let total = open.document.table().line_count();
                    let texts = open
                        .document
                        .table()
                        .lines_text(from, total - from)
                        .map_err(|error| error.to_string())?;
                    for (index, text) in texts.iter().enumerate() {
                        if text.contains(query.as_str()) {
                            matched.push(u32::try_from(from + index).unwrap_or(u32::MAX));
                        }
                    }
                }
                ("appended", lines)
            }
        };
        Ok(TailPollDto {
            outcome: outcome.to_owned(),
            appended_lines,
            filter_total: open.filter.as_ref().map(|(_, lines)| lines.len()),
            stats: stats(id, open),
        })
    })
}
