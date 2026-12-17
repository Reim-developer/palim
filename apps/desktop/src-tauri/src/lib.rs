#![deny(clippy::pedantic, clippy::all, clippy::nursery, clippy::perf)]
//! Palim desktop shell: Tauri commands over `palim-core`.
//!
//! The frontend renders a virtualized window of lines and sends edits
//! as (line, column) operations; the document, journal, and undo
//! history live here in Rust, so the GUI never holds the whole file.

use std::path::Path;
use std::sync::Mutex;

use palim_core::{Document, LineEnding, TextEncoding};
use serde::Serialize;
use tauri::State;

/// Editor state shared by commands.
#[derive(Default)]
pub struct EditorState {
    document: Mutex<Option<Document>>,
}

/// Document statistics returned to the frontend.
#[derive(Serialize)]
#[allow(clippy::struct_excessive_bools)] // Serialized DTO, not state machine.
pub struct Stats {
    path: String,
    bytes: usize,
    lines: usize,
    dirty: bool,
    recovered_transactions: usize,
    torn_tail: bool,
    can_undo: bool,
    can_redo: bool,
    encoding: String,
    detection: String,
    decode_errors: bool,
    line_ending: String,
}

fn stats(document: &mut Document) -> Stats {
    Stats {
        path: document.path().display().to_string(),
        bytes: document.len(),
        lines: document.table().line_count(),
        dirty: document.is_dirty(),
        recovered_transactions: document.recovery().transactions,
        torn_tail: document.recovery().torn_tail,
        can_undo: document.table().can_undo(),
        can_redo: document.table().can_redo(),
        encoding: document.encoding().label().to_owned(),
        detection: document.detection().label().to_owned(),
        decode_errors: document.had_decode_errors(),
        line_ending: document.line_ending().label().to_owned(),
    }
}

fn with_document<T>(
    state: &State<'_, EditorState>,
    action: impl FnOnce(&mut Document) -> Result<T, String>,
) -> Result<T, String> {
    let mut guard = state
        .document
        .lock()
        .map_err(|_| "editor state lock poisoned".to_owned())?;
    let document = guard.as_mut().ok_or("no document open")?;
    let result = action(document);
    drop(guard);
    result
}

/// Byte offset of (line, character column), clamped to the line.
fn offset_of(document: &mut Document, line: usize, column: usize) -> Result<usize, String> {
    let range = document
        .table()
        .line_range(line)
        .ok_or_else(|| format!("line {line} is outside the document"))?;
    let text = document
        .table()
        .text_range(range.clone())
        .map_err(|error| error.to_string())?;
    let within = text
        .char_indices()
        .nth(column)
        .map_or(text.len(), |(index, _)| index);
    Ok(range.start + within)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn open_document(state: State<'_, EditorState>, path: &str) -> Result<Stats, String> {
    let mut document = Document::open(Path::new(path)).map_err(|error| error.to_string())?;
    let result = stats(&mut document);
    let mut guard = state
        .document
        .lock()
        .map_err(|_| "editor state lock poisoned".to_owned())?;
    *guard = Some(document);
    drop(guard);
    Ok(result)
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn get_lines(
    state: State<'_, EditorState>,
    start: usize,
    count: usize,
) -> Result<Vec<String>, String> {
    with_document(&state, |document| {
        let total = document.table().line_count();
        let mut lines = Vec::new();
        for line in start..(start + count).min(total) {
            lines.push(
                document
                    .table()
                    .line_text(line)
                    .map_err(|error| error.to_string())?
                    .unwrap_or_default(),
            );
        }
        Ok(lines)
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn insert_text(
    state: State<'_, EditorState>,
    line: usize,
    column: usize,
    text: &str,
) -> Result<Stats, String> {
    with_document(&state, |document| {
        let offset = offset_of(document, line, column)?;
        document
            .insert(offset, text)
            .map_err(|error| error.to_string())?;
        Ok(stats(document))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn delete_range(
    state: State<'_, EditorState>,
    start_line: usize,
    start_column: usize,
    end_line: usize,
    end_column: usize,
) -> Result<Stats, String> {
    with_document(&state, |document| {
        let start = offset_of(document, start_line, start_column)?;
        let end = offset_of(document, end_line, end_column)?;
        document
            .delete(start..end)
            .map_err(|error| error.to_string())?;
        Ok(stats(document))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn undo(state: State<'_, EditorState>) -> Result<Stats, String> {
    with_document(&state, |document| {
        document.undo().map_err(|error| error.to_string())?;
        Ok(stats(document))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn redo(state: State<'_, EditorState>) -> Result<Stats, String> {
    with_document(&state, |document| {
        document.redo().map_err(|error| error.to_string())?;
        Ok(stats(document))
    })
}

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn save(state: State<'_, EditorState>) -> Result<Stats, String> {
    with_document(&state, |document| {
        document.save().map_err(|error| error.to_string())?;
        Ok(stats(document))
    })
}

/// One search match, located for the frontend result list.
#[derive(Serialize)]
pub struct FindMatch {
    line: usize,
    column: usize,
    offset: usize,
}

/// Matches returned per search; the panel reports truncation.
const FIND_LIMIT: usize = 1000;

#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn find(state: State<'_, EditorState>, query: &str) -> Result<Vec<FindMatch>, String> {
    with_document(&state, |document| {
        let offsets = document.table().find_all(query);
        let mut matches = Vec::new();
        for offset in offsets.into_iter().take(FIND_LIMIT) {
            // Binary search the line whose start is the greatest
            // start not past the match offset.
            let total = document.table().line_count();
            let (mut low, mut high) = (0, total);
            while low + 1 < high {
                let mid = low + (high - low) / 2;
                match document.table().line_start(mid) {
                    Some(start) if start <= offset => low = mid,
                    _ => high = mid,
                }
            }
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
        Ok(matches)
    })
}

/// Changes the document encoding. Mode `convert` keeps the text
/// and re-encodes on save; mode `reopen` re-reads the file bytes
/// under the new encoding, discarding unsaved edits.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn set_encoding(
    state: State<'_, EditorState>,
    encoding: &str,
    mode: &str,
) -> Result<Stats, String> {
    let encoding =
        TextEncoding::from_label(encoding).ok_or_else(|| format!("unknown encoding {encoding}"))?;
    with_document(&state, |document| {
        match mode {
            "convert" => document.set_encoding(encoding),
            "reopen" => document
                .reopen_with_encoding(encoding)
                .map_err(|error| error.to_string())?,
            other => return Err(format!("unknown encoding mode {other}")),
        }
        Ok(stats(document))
    })
}

/// Converts line endings on the next save.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
fn set_line_ending(state: State<'_, EditorState>, line_ending: &str) -> Result<Stats, String> {
    let line_ending = LineEnding::from_label(line_ending)
        .ok_or_else(|| format!("unknown line ending {line_ending}"))?;
    with_document(&state, |document| {
        document.set_line_ending(line_ending);
        Ok(stats(document))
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
fn replace_all(
    state: State<'_, EditorState>,
    query: &str,
    replacement: &str,
) -> Result<ReplaceResult, String> {
    with_document(&state, |document| {
        let replaced = document
            .replace_all(query, replacement)
            .map_err(|error| error.to_string())?;
        Ok(ReplaceResult {
            stats: stats(document),
            replaced,
        })
    })
}

/// Runs the Palim desktop application.
///
/// # Panics
///
/// Panics if the Tauri runtime fails to start.
pub fn run() {
    tauri::Builder::default()
        .manage(EditorState::default())
        .invoke_handler(tauri::generate_handler![
            open_document,
            get_lines,
            insert_text,
            delete_range,
            undo,
            redo,
            save,
            find,
            set_encoding,
            set_line_ending,
            replace_all
        ])
        .run(tauri::generate_context!())
        .expect("failed to run Palim");
}
