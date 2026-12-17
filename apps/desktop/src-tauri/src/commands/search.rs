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

/// Builds the preview for one match: the line trimmed of
/// leading whitespace, windowed around the match when the line
/// is long, with the match's character offset inside it.
fn preview_for(line: &str, column: usize) -> (String, usize) {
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
        let mut cursor = 0_usize;
        let mut line = 0_usize;
        for position in finder.find_iter(&folded) {
            if self.whole_word {
                let before = String::from_utf8_lossy(&haystack[..position])
                    .chars()
                    .next_back();
                let after = String::from_utf8_lossy(&haystack[position + self.needle.len()..])
                    .chars()
                    .next();
                if before.is_some_and(is_word_char) || after.is_some_and(is_word_char) {
                    continue;
                }
            }
            line += memchr::memchr_iter(b'\n', &haystack[cursor..position]).count();
            cursor = position;
            count += 1;
            self.total += 1;
            if self.matches.len() >= FOLDER_MATCH_LIMIT {
                continue;
            }
            let line_start = memchr::memrchr(b'\n', &haystack[..position]).map_or(0, |at| at + 1);
            let line_end = memchr::memchr(b'\n', &haystack[position..])
                .map_or(haystack.len(), |at| position + at);
            let line_bytes = &haystack[line_start..line_end];
            let line_bytes = line_bytes.strip_suffix(b"\r").unwrap_or(line_bytes);
            let line_text = String::from_utf8_lossy(line_bytes);
            let column = String::from_utf8_lossy(&haystack[line_start..position])
                .chars()
                .count();
            let (preview, preview_column) = preview_for(&line_text, column);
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

    fn fixture(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("palim-folder-search-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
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
        root
    }

    #[test]
    fn search_respects_ignore_rules_and_skips_binary() {
        let root = fixture("ignore");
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
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn case_and_whole_word_narrow_matches() {
        let root = fixture("options");
        let sensitive = search_folder_at(&root, "needle", true, false, &[]).unwrap();
        assert_eq!(sensitive.total, 4);
        let whole = search_folder_at(&root, "needle", false, true, &[]).unwrap();
        assert_eq!(whole.total, 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn utf16_files_are_searched_as_text() {
        let root = fixture("utf16");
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
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dirty_override_replaces_disk_content() {
        let root = fixture("override");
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
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn subfolder_root_searches_only_that_tree() {
        let root = fixture("subfolder");
        let result =
            search_folder_at(&root.join("src"), "needle", false, false, &[]).unwrap();
        assert_eq!(result.total, 2);
        assert_eq!(result.files, 1);
        assert_eq!(result.matches[0].relative_path, "main.rs");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_query_and_missing_root() {
        let root = fixture("empty");
        let result = search_folder_at(&root, "", false, false, &[]).unwrap();
        assert_eq!(result.total, 0);
        assert!(search_folder_at(&root.join("notes.md"), "x", false, false, &[]).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
