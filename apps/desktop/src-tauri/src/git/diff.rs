//! One file's diff, bounded in lines, bytes, and line length.

use std::path::Path;

use git2::{Delta, Diff, DiffOptions, Patch};
use serde::Serialize;

use super::{open, validate_relative_path, DIFF_BYTE_LIMIT, DIFF_LINE_CHAR_LIMIT, DIFF_LINE_LIMIT};

/// One diff line. `kind` is `meta` (file header), `hunk`
/// (`@@ ... @@`), `context`, `add`, or `del`. The text carries
/// no trailing newline and no leading `+`/`-`/` ` marker; the
/// kind is the marker.
#[derive(Serialize)]
pub struct GitDiffLine {
    pub kind: &'static str,
    pub text: String,
}

/// A bounded diff for one file. `binary` files carry no lines.
/// `truncated` means lines past the cap were omitted.
#[derive(Serialize)]
pub struct GitDiff {
    pub path: String,
    pub staged: bool,
    pub binary: bool,
    pub truncated: bool,
    pub lines: Vec<GitDiffLine>,
}

/// Diff of `path` (repository-relative): staged compares HEAD
/// against the index, unstaged compares the index against the
/// working tree and includes untracked content, so a new file
/// shows as all additions.
pub fn diff(root: &Path, path: &str, staged: bool) -> Result<GitDiff, String> {
    diff_with_limits(root, path, staged, DIFF_LINE_LIMIT, DIFF_BYTE_LIMIT)
}

pub(super) fn diff_with_limits(
    root: &Path,
    path: &str,
    staged: bool,
    line_limit: usize,
    byte_limit: usize,
) -> Result<GitDiff, String> {
    let relative = validate_relative_path(path)?;
    let repository =
        open(root)?.ok_or_else(|| "This folder is not in a Git repository".to_owned())?;

    let mut options = DiffOptions::new();
    options.context_lines(3);
    let diff = if staged {
        let head_tree = match repository.head() {
            Ok(head) => Some(
                head.peel_to_tree()
                    .map_err(|error| error.message().to_owned())?,
            ),
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => None,
            Err(error) => return Err(error.message().to_owned()),
        };
        repository
            .diff_tree_to_index(head_tree.as_ref(), None, Some(&mut options))
            .map_err(|error| error.message().to_owned())?
    } else {
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .show_untracked_content(true);
        repository
            .diff_index_to_workdir(None, Some(&mut options))
            .map_err(|error| error.message().to_owned())?
    };

    /* Find the delta by exact path instead of a pathspec:
     * pathspecs glob, and a file named "[draft].txt" must diff
     * itself, not whatever the pattern matches. Delta listing
     * is cheap; only the chosen file's patch is materialized. */
    let index = find_delta(&diff, &relative).ok_or_else(|| {
        format!(
            "No {} changes in {path}",
            if staged { "staged" } else { "unstaged" }
        )
    })?;
    let delta = diff
        .get_delta(index)
        .ok_or_else(|| "The diff changed while it was read; refresh".to_owned())?;

    let mut result = GitDiff {
        path: path.to_owned(),
        staged,
        binary: delta.flags().contains(git2::DiffFlags::BINARY),
        truncated: false,
        lines: Vec::new(),
    };
    let mut used = 0_usize;
    push_line(
        &mut result,
        &mut used,
        "meta",
        bounded_text(file_header(&delta).as_bytes()),
        line_limit,
        byte_limit,
    );
    if result.binary {
        return Ok(result);
    }

    let file_patch = Patch::from_diff(&diff, index).map_err(|error| error.message().to_owned())?;
    let Some(file_patch) = file_patch else {
        /* A mode-only change or a submodule pointer has a delta
         * but no patch; the header line above is the whole diff. */
        return Ok(result);
    };
    /* The delta flag alone misses untracked binary files; the
     * patch knows. Binary content never crosses as lines. */
    if file_patch.delta().flags().contains(git2::DiffFlags::BINARY) {
        result.binary = true;
        return Ok(result);
    }
    for hunk_index in 0..file_patch.num_hunks() {
        let (hunk, line_count) = file_patch
            .hunk(hunk_index)
            .map_err(|error| error.message().to_owned())?;
        if !push_line(
            &mut result,
            &mut used,
            "hunk",
            bounded_text(hunk.header()),
            line_limit,
            byte_limit,
        ) {
            return Ok(result);
        }
        for line_index in 0..line_count {
            let line = file_patch
                .line_in_hunk(hunk_index, line_index)
                .map_err(|error| error.message().to_owned())?;
            let kind = match line.origin() {
                '+' => "add",
                '-' => "del",
                ' ' => "context",
                /* "\ No newline at end of file" and friends. */
                _ => "meta",
            };
            /* Slice before copying: one line can be the whole
             * file (a minified bundle, a base64 blob), and the
             * caps must bite on the borrowed bytes, not after
             * a whole-line allocation. */
            if !push_line(
                &mut result,
                &mut used,
                kind,
                bounded_text(line.content()),
                line_limit,
                byte_limit,
            ) {
                return Ok(result);
            }
        }
    }
    Ok(result)
}

fn find_delta(diff: &Diff<'_>, relative: &Path) -> Option<usize> {
    diff.deltas().position(|delta| {
        delta.new_file().path() == Some(relative) || delta.old_file().path() == Some(relative)
    })
}

fn file_header(delta: &git2::DiffDelta<'_>) -> String {
    let old = delta
        .old_file()
        .path()
        .map(|path| path.to_string_lossy().replace('\\', "/"));
    let new = delta
        .new_file()
        .path()
        .map(|path| path.to_string_lossy().replace('\\', "/"));
    match delta.status() {
        Delta::Added | Delta::Untracked => format!("new file: {}", new.unwrap_or_default()),
        Delta::Deleted => format!("deleted: {}", old.unwrap_or_default()),
        Delta::Renamed | Delta::Copied => format!(
            "renamed: {} -> {}",
            old.unwrap_or_default(),
            new.unwrap_or_default()
        ),
        Delta::Typechange => format!("type changed: {}", new.unwrap_or_default()),
        _ => {
            let old_mode = delta.old_file().mode();
            let new_mode = delta.new_file().mode();
            let name = new.unwrap_or_default();
            if old_mode == new_mode {
                name
            } else {
                format!(
                    "mode {:o} -> {:o}: {name}",
                    old_mode as i32, new_mode as i32
                )
            }
        }
    }
}

/// One line's display text, already within the character cap,
/// plus whether the cap shortened it.
struct BoundedText {
    text: String,
    shortened: bool,
}

/// Bounds raw diff bytes to [`DIFF_LINE_CHAR_LIMIT`] characters
/// without copying the whole line first. Trailing CR/LF are
/// trimmed on the borrowed bytes; then at most four bytes per
/// kept character are converted, so a megabyte-long line costs
/// a four-KiB copy. Anything past that slice is certainly over
/// the character cap: a character is at most four bytes, and
/// invalid bytes only add replacement characters.
fn bounded_text(content: &[u8]) -> BoundedText {
    let mut end = content.len();
    while end > 0 && matches!(content[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    let content = &content[..end];
    let slice = &content[..content.len().min(DIFF_LINE_CHAR_LIMIT * 4)];
    let lossy = String::from_utf8_lossy(slice);
    let mut chars = lossy.chars();
    let text: String = chars.by_ref().take(DIFF_LINE_CHAR_LIMIT).collect();
    let shortened = slice.len() < content.len() || chars.next().is_some();
    BoundedText { text, shortened }
}

/// Appends one line within the caps. Returns false when a cap
/// bites and the caller must stop; `truncated` then says the
/// rest was omitted. One over-long line is shortened with a
/// visible marker instead of crossing IPC whole.
fn push_line(
    result: &mut GitDiff,
    used: &mut usize,
    kind: &'static str,
    bounded: BoundedText,
    line_limit: usize,
    byte_limit: usize,
) -> bool {
    if result.lines.len() >= line_limit {
        result.truncated = true;
        return false;
    }
    if *used >= byte_limit {
        result.truncated = true;
        return false;
    }
    let mut text = bounded.text;
    if bounded.shortened {
        text.push_str(" ...");
        result.truncated = true;
    }
    if *used + text.len() > byte_limit {
        result.truncated = true;
        return false;
    }
    *used += text.len();
    result.lines.push(GitDiffLine { kind, text });
    true
}
