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
        /* Offsets ascend, so line and column advance
         * incrementally over the disjoint spans between
         * matches. Locating each match from its line start
         * instead rescanned the line per match, which is
         * quadratic when a thousand matches share one huge
         * line. */
        let mut previous: Option<(usize, usize, usize)> = None;
        for offset in offsets.into_iter().take(FIND_LIMIT) {
            let (line, column) = match previous {
                None => {
                    let line = document.table().line_at_offset(offset);
                    let line_start = document.table().line_start(line).unwrap_or(0);
                    let column = document.table().char_count_in(line_start..offset);
                    (line, column)
                }
                Some((previous_offset, previous_line, previous_column)) => {
                    let newlines = document.table().newlines_in(previous_offset..offset);
                    if newlines == 0 {
                        let column = previous_column
                            + document.table().char_count_in(previous_offset..offset);
                        (previous_line, column)
                    } else {
                        let line_start = document
                            .table()
                            .last_newline_in(previous_offset..offset)
                            .map_or(previous_offset, |at| at + 1);
                        let column = document.table().char_count_in(line_start..offset);
                        (previous_line + newlines, column)
                    }
                }
            };
            previous = Some((offset, line, column));
            matches.push(FindMatch {
                line,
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

/* ---- Search in folder ----
 * Literal search across a workspace tree. The walk uses the
 * `ignore` crate (the walker ripgrep uses), so .gitignore,
 * .ignore, global excludes, and hidden files behave as users
 * expect; matching is `memmem` over file bytes, transcoding
 * non-UTF-8 files through the core encoding detection first.
 * Dirty open documents are searched from their in-memory text
 * instead of disk, so results match what the editor shows. */

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Matches returned per folder search; the panel reports the
/// true total and truncation.
const FOLDER_MATCH_LIMIT: usize = 2000;
/// Files larger than this are skipped and counted, never read
/// whole into memory for a search.
const FOLDER_FILE_LIMIT: u64 = 64 * 1024 * 1024;
/// Preview line length cap, in characters.
const PREVIEW_LIMIT: usize = 240;

/// One match in one file of the searched folder.
#[derive(Serialize)]
pub struct FolderMatch {
    path: String,
    relative_path: String,
    line: usize,
    column: usize,
    end_column: usize,
    preview: String,
    /// Character offset of the match inside `preview`.
    preview_column: usize,
}

/// Folder-search outcome: capped matches, true totals.
#[derive(Serialize)]
pub struct FolderSearchResult {
    matches: Vec<FolderMatch>,
    total: usize,
    files: usize,
    truncated: bool,
    /// Files skipped for size or read errors. Binary files are
    /// not counted: they are not text and not searched.
    skipped_files: usize,
}

struct FolderSearch {
    root: PathBuf,
    needle: Vec<u8>,
    query_chars: usize,
    case_sensitive: bool,
    whole_word: bool,
    matches: Vec<FolderMatch>,
    total: usize,
    files: usize,
    skipped_files: usize,
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Characters in `bytes` under lossy UTF-8 decoding, the
/// count `String::from_utf8_lossy(bytes).chars().count()`
/// would give, without allocating the decoded string for a
/// span that may be most of a huge line.
fn lossy_char_count(bytes: &[u8]) -> usize {
    bytes
        .utf8_chunks()
        .map(|chunk| chunk.valid().chars().count() + usize::from(!chunk.invalid().is_empty()))
        .sum()
}

/// First character of `bytes` under lossy decoding. A lossy
/// character is decided within its first four bytes, so a
/// bounded prefix decides it; decoding the whole suffix to
/// read one character made whole-word search quadratic.
fn first_lossy_char(bytes: &[u8]) -> Option<char> {
    String::from_utf8_lossy(&bytes[..bytes.len().min(8)])
        .chars()
        .next()
}

/// Last character of `bytes` under lossy decoding, from a
/// bounded suffix: decoding resynchronizes at any leading or
/// ASCII byte, and a character is at most four bytes, so the
/// last character is decided inside the final eight bytes.
fn last_lossy_char(bytes: &[u8]) -> Option<char> {
    String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(8)..])
        .chars()
        .next_back()
}

/// Byte offset and character count of the first
/// non-whitespace character in `haystack[line_start..line_end]`,
/// scanning only the leading whitespace itself.
fn trimmed_line_start(haystack: &[u8], line_start: usize, line_end: usize) -> (usize, usize) {
    let mut position = line_start;
    let mut chars = 0_usize;
    while position < line_end {
        let first = haystack[position];
        let width = match first {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            /* A continuation or invalid byte decodes lossily
             * to the replacement character, not whitespace. */
            _ => break,
        };
        if position + width > line_end {
            break;
        }
        let Ok(text) = std::str::from_utf8(&haystack[position..position + width]) else {
            break;
        };
        let Some(ch) = text.chars().next() else {
            break;
        };
        if !ch.is_whitespace() {
            break;
        }
        position += width;
        chars += 1;
    }
    (position, chars)
}

/// Cached facts about the line currently being previewed, so
/// matches sharing a long line do not each rescan it: the
/// line end, its trimmed start, and its trimmed character
/// count are computed once per line, and each preview then
/// extracts only its bounded window around the match.
struct LinePreview {
    start: usize,
    end: usize,
    trimmed_start: usize,
    trimmed_chars: usize,
    total_chars: Option<usize>,
}

impl LinePreview {
    fn new(haystack: &[u8], line_start: usize, position: usize) -> Self {
        let mut end =
            memchr::memchr(b'\n', &haystack[position..]).map_or(haystack.len(), |at| position + at);
        if end > line_start && haystack[end - 1] == b'\r' {
            end -= 1;
        }
        let (trimmed_start, trimmed_chars) = trimmed_line_start(haystack, line_start, end);
        Self {
            start: line_start,
            end,
            trimmed_start,
            trimmed_chars,
            total_chars: None,
        }
    }

    /// The preview for a match at byte `position` whose
    /// character column in the untrimmed line is `column`:
    /// the line trimmed of leading whitespace, windowed
    /// around the match when the line is long, with the
    /// match's character offset inside the preview.
    fn preview(&mut self, haystack: &[u8], position: usize, column: usize) -> (String, usize) {
        let column = column.saturating_sub(self.trimmed_chars);
        let total = *self
            .total_chars
            .get_or_insert_with(|| lossy_char_count(&haystack[self.trimmed_start..self.end]));
        if total <= PREVIEW_LIMIT {
            return (
                String::from_utf8_lossy(&haystack[self.trimmed_start..self.end]).into_owned(),
                column,
            );
        }
        let start = column.saturating_sub(80).min(total - PREVIEW_LIMIT);
        let end = start + PREVIEW_LIMIT;
        let needed_before = column - start;
        let needed_after = end - column;
        /* Extract only the window: at most PREVIEW_LIMIT
         * characters on either side of the match, each at
         * most four source bytes. The prefix slice starts a
         * margin before the window so lossy decoding has
         * resynchronized by the window's first character;
         * the suffix starts at the match (or at the trimmed
         * start, when the match lies in the trimmed leading
         * whitespace), which is a decoding boundary. */
        let prefix_start = position
            .saturating_sub(needed_before * 4 + 16)
            .max(self.trimmed_start)
            .min(position);
        let prefix: String = String::from_utf8_lossy(&haystack[prefix_start..position])
            .chars()
            .rev()
            .take(needed_before)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        let suffix_start = position.max(self.trimmed_start);
        let suffix_end = (suffix_start + needed_after * 4 + 16).min(self.end);
        let suffix: String = String::from_utf8_lossy(&haystack[suffix_start..suffix_end])
            .chars()
            .take(needed_after)
            .collect();
        let mut preview = String::new();
        if start > 0 {
            preview.push('…');
        }
        preview.push_str(&prefix);
        preview.push_str(&suffix);
        if end < total {
            preview.push('…');
        }
        (preview, needed_before + usize::from(start > 0))
    }
}

impl FolderSearch {
    /// Searches one file's UTF-8 bytes; returns its match count.
    fn search_bytes(&mut self, path: &Path, haystack: &[u8]) -> usize {
        if self.needle.is_empty() || self.needle.len() > haystack.len() {
            return 0;
        }
        let folded: Cow<'_, [u8]> = if self.case_sensitive {
            Cow::Borrowed(haystack)
        } else {
            /* ASCII case folding only: byte positions are
             * preserved, so columns and previews stay exact.
             * Non-ASCII case pairs need a sensitive search. */
            Cow::Owned(haystack.to_ascii_lowercase())
        };
        let finder = memchr::memmem::Finder::new(&self.needle);
        let relative_path = path.strip_prefix(&self.root).map_or_else(
            |_| path.display().to_string(),
            |relative| {
                relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
            },
        );
        let mut count = 0_usize;
        /* Line, line start, and column advance incrementally
         * over the disjoint spans between accepted matches,
         * and the preview line facts are cached per line.
         * Locating each match from its line boundaries and
         * collecting the whole line per match was quadratic
         * when many matches shared one long line (a minified
         * file, a log line), and the whole-word check decoded
         * the whole prefix and suffix per match. */
        let mut cursor = 0_usize;
        let mut line = 0_usize;
        let mut line_start = 0_usize;
        let mut column = 0_usize;
        let mut preview_line: Option<LinePreview> = None;
        for position in finder.find_iter(&folded) {
            if self.whole_word {
                let before = last_lossy_char(&haystack[..position]);
                let after = first_lossy_char(&haystack[position + self.needle.len()..]);
                if before.is_some_and(is_word_char) || after.is_some_and(is_word_char) {
                    continue;
                }
            }
            count += 1;
            self.total += 1;
            if self.matches.len() >= FOLDER_MATCH_LIMIT {
                continue;
            }
            let span = &haystack[cursor..position];
            let newlines = memchr::memchr_iter(b'\n', span).count();
            if newlines > 0 {
                line += newlines;
                line_start = cursor + memchr::memrchr(b'\n', span).map_or(0, |at| at + 1);
                column = lossy_char_count(&haystack[line_start..position]);
                preview_line = None;
            } else {
                column += lossy_char_count(span);
            }
            cursor = position;
            let cached = preview_line
                .get_or_insert_with(|| LinePreview::new(haystack, line_start, position));
            if cached.start != line_start {
                *cached = LinePreview::new(haystack, line_start, position);
            }
            let (preview, preview_column) = cached.preview(haystack, position, column);
            self.matches.push(FolderMatch {
                path: path.display().to_string(),
                relative_path: relative_path.clone(),
                line,
                column,
                end_column: column + self.query_chars,
                preview,
                preview_column,
            });
        }
        if count > 0 {
            self.files += 1;
        }
        count
    }

    /// Reads and searches one file from disk.
    fn search_file(&mut self, path: &Path) {
        let Ok(metadata) = std::fs::metadata(path) else {
            self.skipped_files += 1;
            return;
        };
        if metadata.len() > FOLDER_FILE_LIMIT {
            self.skipped_files += 1;
            return;
        }
        let Ok(bytes) = std::fs::read(path) else {
            self.skipped_files += 1;
            return;
        };
        let sample = &bytes[..bytes.len().min(256 * 1024)];
        let (encoding, _) = palim_core::detect(sample);
        /* A NUL in the head of a file that is not UTF-16/32
         * text means binary; it is excluded, not searched. */
        let wide = matches!(
            encoding,
            palim_core::TextEncoding::Utf16Le
                | palim_core::TextEncoding::Utf16Be
                | palim_core::TextEncoding::Utf32Le
                | palim_core::TextEncoding::Utf32Be
        );
        if !wide && bytes[..bytes.len().min(8192)].contains(&0) {
            return;
        }
        if encoding.is_plain_utf8() {
            self.search_bytes(path, &bytes);
        } else {
            let (text, _) = encoding.decode(&bytes);
            self.search_bytes(path, text.as_bytes());
        }
    }
}

/// Searches `root` for the literal `query`. `overrides` are
/// dirty open documents (path, current text) under the root:
/// they are searched from memory and their disk files skipped,
/// so unsaved edits are what results describe.
///
/// # Errors
///
/// Returns an error when `root` is not a directory.
pub fn search_folder_at(
    root: &Path,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    overrides: &[(PathBuf, String)],
) -> Result<FolderSearchResult, String> {
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    let mut search = FolderSearch {
        root: root.to_path_buf(),
        needle: if case_sensitive {
            query.as_bytes().to_vec()
        } else {
            query.as_bytes().to_ascii_lowercase()
        },
        query_chars: query.chars().count(),
        case_sensitive,
        whole_word,
        matches: Vec::new(),
        total: 0,
        files: 0,
        skipped_files: 0,
    };
    if query.is_empty() {
        return Ok(FolderSearchResult {
            matches: Vec::new(),
            total: 0,
            files: 0,
            truncated: false,
            skipped_files: 0,
        });
    }
    let override_paths: HashSet<PathBuf> = overrides.iter().map(|(path, _)| path.clone()).collect();
    for (path, text) in overrides {
        if path.starts_with(root) {
            search.search_bytes(path, text.as_bytes());
        }
    }
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .require_git(false)
        .follow_links(true)
        .sort_by_file_path(std::cmp::Ord::cmp)
        .filter_entry(|entry| {
            /* Dotfiles are searched (.github, .env); only the
             * repository internals and journal artifacts are
             * excluded by name. */
            entry.depth() == 0
                || (entry.file_name() != ".git"
                    && !entry
                        .file_name()
                        .to_string_lossy()
                        .ends_with(".palim-journal"))
        })
        .build();
    for entry in walker {
        let Ok(entry) = entry else {
            search.skipped_files += 1;
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let path = entry.path();
        if override_paths.contains(path) {
            continue;
        }
        search.search_file(path);
    }
    search.matches.sort_by(|left, right| {
        left.relative_path
            .cmp(&right.relative_path)
            .then(left.line.cmp(&right.line))
            .then(left.column.cmp(&right.column))
    });
    Ok(FolderSearchResult {
        truncated: search.total > search.matches.len(),
        matches: search.matches,
        total: search.total,
        files: search.files,
        skipped_files: search.skipped_files,
    })
}

/// Searches a folder off the command thread: a large tree must
/// not block editing. Dirty open documents under the root are
/// snapshotted first and searched from memory.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn search_folder(
    state: State<'_, EditorState>,
    root: String,
    query: String,
    case_sensitive: bool,
    whole_word: bool,
) -> Result<FolderSearchResult, String> {
    let root_path = PathBuf::from(&root);
    let overrides: Vec<(PathBuf, String)> = {
        let mut documents = crate::state::lock(&state)?;
        let mut found = Vec::new();
        for open in documents.by_id.values_mut() {
            if open.image.is_some() || !open.document.is_dirty() {
                continue;
            }
            let Some(path) = open.document.path().map(Path::to_path_buf) else {
                continue;
            };
            if !path.starts_with(&root_path)
                || open.document.len() > usize::try_from(FOLDER_FILE_LIMIT).unwrap_or(usize::MAX)
            {
                continue;
            }
            if let Ok(text) = open.document.table().text() {
                found.push((path, text));
            }
        }
        drop(documents);
        found
    };
    tauri::async_runtime::spawn_blocking(move || {
        search_folder_at(&root_path, &query, case_sensitive, whole_word, &overrides)
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod folder_search_tests {
    use super::*;

    fn fixture(_name: &str) -> (tempfile::TempDir, PathBuf) {
        let guard = tempfile::tempdir().unwrap();
        let root = guard.path().to_path_buf();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src").join("main.rs"),
            "fn main() {\n    let needle = 1;\n    NEEDLE again\n}\n",
        )
        .unwrap();
        std::fs::write(root.join("notes.md"), "a needle here\nneedles plural\n").unwrap();
        std::fs::write(root.join(".gitignore"), "ignored.txt\nbuild/\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "needle ignored\n").unwrap();
        std::fs::create_dir_all(root.join("build")).unwrap();
        std::fs::write(root.join("build").join("out.txt"), "needle built\n").unwrap();
        std::fs::write(root.join(".hidden.txt"), "needle hidden\n").unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git").join("config"), "needle git\n").unwrap();
        std::fs::write(root.join("blob.bin"), b"needle\0binary needle").unwrap();
        std::fs::write(
            root.join("src").join("main.rs.palim-journal"),
            "needle journal\n",
        )
        .unwrap();
        (guard, root)
    }

    #[test]
    fn search_respects_ignore_rules_and_skips_binary() {
        let (_temp_guard_135, root) = fixture("ignore");
        let result = search_folder_at(&root, "needle", false, false, &[]).unwrap();
        assert_eq!(result.total, 5);
        assert_eq!(result.files, 3);
        assert!(!result.truncated);
        let paths: Vec<&str> = result
            .matches
            .iter()
            .map(|found| found.relative_path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec![
                ".hidden.txt",
                "notes.md",
                "notes.md",
                "src/main.rs",
                "src/main.rs"
            ]
        );
        let first = &result.matches[3];
        assert_eq!((first.line, first.column), (1, 8));
        assert_eq!(first.preview, "let needle = 1;");
        assert_eq!(first.preview_column, 4);
    }

    #[test]
    fn case_and_whole_word_narrow_matches() {
        let (_temp_guard_136, root) = fixture("options");
        let sensitive = search_folder_at(&root, "needle", true, false, &[]).unwrap();
        assert_eq!(sensitive.total, 4);
        let whole = search_folder_at(&root, "needle", false, true, &[]).unwrap();
        assert_eq!(whole.total, 4);
    }

    #[test]
    fn utf16_files_are_searched_as_text() {
        let (_temp_guard_137, root) = fixture("utf16");
        let text = "first\nsecond needle\n";
        let mut bytes = vec![0xff, 0xfe];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(root.join("wide.txt"), bytes).unwrap();
        let result = search_folder_at(&root, "needle", true, false, &[]).unwrap();
        let wide = result
            .matches
            .iter()
            .find(|found| found.relative_path == "wide.txt")
            .unwrap();
        assert_eq!((wide.line, wide.column), (1, 7));
        assert_eq!(wide.preview, "second needle");
    }

    #[test]
    fn dirty_override_replaces_disk_content() {
        let (_temp_guard_138, root) = fixture("override");
        let path = root.join("notes.md");
        let overrides = vec![(path, "unsaved needle\n".to_owned())];
        let result = search_folder_at(&root, "needle", false, false, &overrides).unwrap();
        assert_eq!(result.total, 4);
        assert!(result
            .matches
            .iter()
            .any(|found| found.preview == "unsaved needle"));
        assert!(!result
            .matches
            .iter()
            .any(|found| found.preview.contains("plural")));
    }

    #[test]
    fn subfolder_root_searches_only_that_tree() {
        let (_temp_guard_139, root) = fixture("subfolder");
        let result = search_folder_at(&root.join("src"), "needle", false, false, &[]).unwrap();
        assert_eq!(result.total, 2);
        assert_eq!(result.files, 1);
        assert_eq!(result.matches[0].relative_path, "main.rs");
    }

    #[test]
    fn empty_query_and_missing_root() {
        let (_temp_guard_140, root) = fixture("empty");
        let result = search_folder_at(&root, "", false, false, &[]).unwrap();
        assert_eq!(result.total, 0);
        assert!(search_folder_at(&root.join("notes.md"), "x", false, false, &[]).is_err());
    }

    /// The naive preview the incremental one replaces:
    /// whole-line lossy decode, trim, collect every char,
    /// window. Kept here as the oracle.
    fn naive_preview(line: &[u8], column: usize) -> (String, usize) {
        let line = String::from_utf8_lossy(line);
        let trimmed = line.trim_start();
        let trimmed_chars = line.chars().count() - trimmed.chars().count();
        let column = column.saturating_sub(trimmed_chars);
        let chars: Vec<char> = trimmed.chars().collect();
        if chars.len() <= PREVIEW_LIMIT {
            return (trimmed.to_owned(), column);
        }
        let start = column.saturating_sub(80).min(chars.len() - PREVIEW_LIMIT);
        let end = start + PREVIEW_LIMIT;
        let mut preview = String::new();
        if start > 0 {
            preview.push('…');
        }
        preview.extend(&chars[start..end]);
        if end < chars.len() {
            preview.push('…');
        }
        (preview, column - start + usize::from(start > 0))
    }

    #[test]
    fn preview_matches_the_naive_whole_line_preview() {
        let mut cases: Vec<(Vec<u8>, &[u8])> = Vec::new();
        cases.push((
            format!("{}needle{}", "a".repeat(5_000), "b".repeat(5_000)).into_bytes(),
            b"needle",
        ));
        cases.push((
            format!("needle{}", "b".repeat(5_000)).into_bytes(),
            b"needle",
        ));
        cases.push((
            format!("{}needle", "a".repeat(5_000)).into_bytes(),
            b"needle",
        ));
        cases.push((
            format!("{}needle{}", "é".repeat(1_000), "é".repeat(1_000)).into_bytes(),
            b"needle",
        ));
        cases.push((
            format!("{}needle{}", " ".repeat(1_000), "x".repeat(1_000)).into_bytes(),
            b"needle",
        ));
        cases.push((
            format!("{}needle{}", "\u{2003}".repeat(300), "x".repeat(1_000)).into_bytes(),
            b"needle",
        ));
        cases.push((b"short needle line".to_vec(), b"needle"));
        let mut invalid = vec![0xff_u8; 2_000];
        invalid.extend_from_slice(b" needle ");
        invalid.extend_from_slice(&[0xe2, 0x82]);
        invalid.extend_from_slice(&"y".repeat(2_000).into_bytes());
        cases.push((invalid, b"needle"));
        let mut invalid_run = Vec::new();
        for _ in 0..1_000 {
            invalid_run.extend_from_slice(&[0xf0, 0x9f, 0x92]);
        }
        invalid_run.extend_from_slice(b"needle");
        invalid_run.extend_from_slice(&[0x80; 500]);
        cases.push((invalid_run, b"needle"));
        cases.push((
            format!("{}needle{}", " ".repeat(1_000), "x".repeat(1_000)).into_bytes(),
            b"   ",
        ));
        for (line, needle) in cases {
            let mut haystack = line.clone();
            haystack.extend_from_slice(b"\r\nnext\n");
            let finder = memchr::memmem::Finder::new(needle);
            let mut cache = LinePreview::new(&haystack, 0, 0);
            let stripped = line.strip_suffix(b"\r").unwrap_or(&line);
            for position in finder.find_iter(&line) {
                let column = lossy_char_count(&haystack[..position]);
                assert_eq!(
                    cache.preview(&haystack, position, column),
                    naive_preview(stripped, column),
                    "preview diverged at byte {position} of {line:?}"
                );
            }
        }
    }

    #[test]
    fn lossy_helpers_match_whole_decoding() {
        let alphabet: &[u8] = &[
            b'a', b' ', 0x80, 0xbf, 0xc3, 0xa9, 0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x92, 0xff, b'\n',
        ];
        let mut state = 0x1234_5678_9abc_def0_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..500 {
            let len = (next() % 64) as usize;
            let bytes: Vec<u8> = (0..len)
                .map(|_| alphabet[usize::try_from(next() % alphabet.len() as u64).unwrap_or(0)])
                .collect();
            let whole = String::from_utf8_lossy(&bytes);
            assert_eq!(lossy_char_count(&bytes), whole.chars().count(), "{bytes:?}");
            assert_eq!(first_lossy_char(&bytes), whole.chars().next(), "{bytes:?}");
            assert_eq!(
                last_lossy_char(&bytes),
                whole.chars().next_back(),
                "{bytes:?}"
            );
        }
    }

    #[test]
    fn long_line_many_matches_columns_and_previews() {
        let (_guard, root) = fixture("longline");
        let line = format!("{}needle", "a".repeat(997)).repeat(50);
        std::fs::write(root.join("long.txt"), format!("{line}\nsecond needle\n")).unwrap();
        let result = search_folder_at(&root, "needle", true, false, &[]).unwrap();
        let long: Vec<&FolderMatch> = result
            .matches
            .iter()
            .filter(|found| found.relative_path == "long.txt")
            .collect();
        assert_eq!(long.len(), 51);
        assert_eq!(
            (long[0].line, long[0].column, long[0].preview_column),
            (0, 997, 81)
        );
        assert!(long[0].preview.starts_with('…'));
        assert_eq!(
            &long[0].preview.chars().skip(81).take(6).collect::<String>(),
            "needle"
        );
        let last_long = long[49];
        assert_eq!(last_long.column, 49 * 1003 + 997);
        assert_eq!(last_long.preview_column, 235);
        assert_eq!(last_long.preview.chars().count(), 241);
        assert!(!last_long.preview.ends_with('…'));
        assert_eq!((long[50].line, long[50].column), (1, 7));
        assert_eq!(long[50].preview, "second needle");
    }

    #[test]
    fn whole_word_on_a_long_invalid_line() {
        let mut haystack = vec![0xff_u8; 10_000];
        haystack.extend_from_slice(b" needle ");
        haystack.extend_from_slice(&[0xff; 100]);
        haystack.extend_from_slice(b"needle");
        haystack.extend_from_slice(b" xneedle");
        let mut search = FolderSearch {
            root: PathBuf::from("/"),
            needle: b"needle".to_vec(),
            query_chars: 6,
            case_sensitive: true,
            whole_word: true,
            matches: Vec::new(),
            total: 0,
            files: 0,
            skipped_files: 0,
        };
        /* The third occurrence is preceded by a word character
         * and rejected; the invalid bytes decode lossily to a
         * non-word replacement character. */
        assert_eq!(search.search_bytes(Path::new("/f.txt"), &haystack), 2);
        assert_eq!(search.matches[0].column, 10_001);
        /* Window shifted to fill the preview near the line end. */
        assert_eq!(search.matches[0].preview_column, 120);
        assert_eq!(search.matches[1].column, 10_001 + 6 + 1 + 100);
    }
}
