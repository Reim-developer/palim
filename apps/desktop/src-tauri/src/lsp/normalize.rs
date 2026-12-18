use std::path::{Path, PathBuf};

use serde_json::Value;

use super::types::{LspCompletion, LspDiagnostic, LspHover, LspLocation, LspRange};
use super::{
    COMPLETION_INSERT_BYTES_LIMIT, COMPLETION_LIMIT, DISPLAY_TEXT_LIMIT,
    LOCATION_CACHE_BYTES_LIMIT, LOCATION_LIMIT, LOCATION_SCAN_BYTES_LIMIT, MAX_SYNC_BYTES,
};

/// Display text from the server, capped by characters so a
/// hostile payload cannot flood the webview. Edit text is
/// never capped this way; it is refused whole instead.
pub(super) fn cap_display(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut capped: String = text.chars().take(limit).collect();
    capped.push_str("...");
    capped
}

/// Documentation in any of its LSP shapes: a plain string or
/// markup content. Markdown is flattened like hover text by
/// the caller when it renders plain.
pub(super) fn documentation_text(value: Option<&Value>) -> Option<String> {
    let text = match value? {
        Value::String(text) => text.clone(),
        Value::Object(_) => value?.get("value")?.as_str()?.to_owned(),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| cap_display(text, DISPLAY_TEXT_LIMIT))
}

/// Editor column (scalar count) to LSP UTF-16 code units.
pub(super) fn char_column_to_utf16(line: &str, column: usize) -> usize {
    line.chars().take(column).map(char::len_utf16).sum()
}

/// LSP UTF-16 code units to editor column, clamped to the line.
pub(super) fn utf16_column_to_char(line: &str, utf16_column: usize) -> usize {
    let mut units = 0;
    for (index, ch) in line.chars().enumerate() {
        if units >= utf16_column {
            return index;
        }
        units += ch.len_utf16();
    }
    line.chars().count()
}

pub(super) fn position_parts(value: Option<&Value>) -> Option<(usize, usize)> {
    let value = value?;
    let line = usize::try_from(value.get("line")?.as_u64()?).ok()?;
    let character = usize::try_from(value.get("character")?.as_u64()?).ok()?;
    Some((line, character))
}

/// One diagnostic as stored between publish and poll:
/// extracted and capped at publish time, so storage is
/// bounded by bytes the store can account, and polling
/// converts positions without cloning the raw payload.
pub(super) struct StoredDiagnostic {
    line: usize,
    start: usize,
    end_line: usize,
    end: usize,
    severity: &'static str,
    severity_code: u64,
    message: String,
    code: Option<String>,
    source: Option<String>,
}

impl StoredDiagnostic {
    /// Extracts the display fields from one raw diagnostic,
    /// capping every string. `None` for a diagnostic with
    /// no usable range.
    pub(super) fn from_value(diagnostic: &Value) -> Option<Self> {
        let range = diagnostic.get("range")?;
        let (line, start) = position_parts(range.get("start"))?;
        let (end_line, end) = position_parts(range.get("end"))?;
        let severity_code = diagnostic
            .get("severity")
            .and_then(Value::as_u64)
            .unwrap_or(3);
        let severity = match severity_code {
            1 => "error",
            2 => "warning",
            _ => "info",
        };
        let message = cap_display(
            diagnostic
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            DISPLAY_TEXT_LIMIT,
        );
        let code = diagnostic.get("code").and_then(|code| match code {
            Value::String(text) if !text.is_empty() => Some(cap_display(text, 200)),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        });
        Some(Self {
            line,
            start,
            end_line,
            end,
            severity,
            severity_code,
            message,
            code,
            source: diagnostic
                .get("source")
                .and_then(Value::as_str)
                .map(|source| cap_display(source, 200)),
        })
    }

    /// Bytes this diagnostic holds in the store.
    pub(super) fn stored_bytes(&self) -> usize {
        self.message.len()
            + self.code.as_ref().map_or(0, String::len)
            + self.source.as_ref().map_or(0, String::len)
            + 64
    }

    /// Whether this diagnostic overlaps the UTF-16 range
    /// `start..=end` given as `(line, character)` pairs.
    pub(super) fn overlaps(&self, start: (usize, usize), end: (usize, usize)) -> bool {
        (self.line, self.start) <= end && start <= (self.end_line, self.end)
    }

    /// The diagnostic as JSON for a code-action context:
    /// the fields quick fixes key on, reconstructed from
    /// the capped stored form.
    pub(super) fn to_value(&self) -> Value {
        let mut value = serde_json::json!({
            "range": {
                "start": { "line": self.line, "character": self.start },
                "end": { "line": self.end_line, "character": self.end },
            },
            "severity": self.severity_code,
            "message": self.message,
        });
        if let Some(code) = &self.code {
            value["code"] = Value::String(code.clone());
        }
        if let Some(source) = &self.source {
            value["source"] = Value::String(source.clone());
        }
        value
    }

    /// The display diagnostic, converting UTF-16 columns
    /// against the caller's line text.
    pub(super) fn to_diagnostic(&self, line_text: &dyn Fn(usize) -> String) -> LspDiagnostic {
        LspDiagnostic {
            line: self.line,
            column: utf16_column_to_char(&line_text(self.line), self.start),
            end_line: self.end_line,
            end_column: utf16_column_to_char(&line_text(self.end_line), self.end),
            severity: self.severity.to_owned(),
            message: match &self.code {
                Some(code) => {
                    cap_display(&format!("{} ({code})", self.message), DISPLAY_TEXT_LIMIT)
                }
                None => self.message.clone(),
            },
            source: self.source.clone(),
        }
    }
}

pub(super) fn completion_kind(kind: Option<u64>) -> Option<String> {
    let label = match kind? {
        1 => "text",
        2 => "method",
        3 => "function",
        4 => "constructor",
        5 => "field",
        6 => "variable",
        7 => "class",
        8 => "interface",
        9 => "module",
        10 => "property",
        11 => "unit",
        12 => "value",
        13 => "enum",
        14 => "keyword",
        15 => "snippet",
        16 => "color",
        17 => "file",
        18 => "reference",
        19 => "folder",
        20 => "enum member",
        21 => "constant",
        22 => "struct",
        23 => "event",
        24 => "operator",
        25 => "type",
        _ => return None,
    };
    Some(label.to_owned())
}

pub(super) fn normalize_completion(result: &Value, line_text: &str) -> Vec<LspCompletion> {
    let empty: &[Value] = &[];
    let items: &[Value] = match result {
        Value::Array(items) => items,
        Value::Object(_) => result
            .get("items")
            .and_then(Value::as_array)
            .map_or(empty, Vec::as_slice),
        _ => empty,
    };
    items
        .iter()
        .take(COMPLETION_LIMIT)
        .filter_map(|item| {
            let label = item.get("label")?.as_str()?.to_owned();
            let edit = item.get("textEdit");
            let insert_text = edit
                .and_then(|edit| edit.get("newText"))
                .and_then(Value::as_str)
                .or_else(|| item.get("insertText").and_then(Value::as_str))
                .unwrap_or(&label);
            /* Insert text is edit text: past the cap the
             * item is dropped whole, never truncated into a
             * different edit, and never cloned to the
             * frontend at message size. */
            if insert_text.len() > COMPLETION_INSERT_BYTES_LIMIT {
                return None;
            }
            let insert_text = insert_text.to_owned();
            let range = edit.and_then(|edit| {
                let range = edit.get("range").or_else(|| edit.get("insert"))?;
                let (line, start) = position_parts(range.get("start"))?;
                let (_, end) = position_parts(range.get("end"))?;
                Some(LspRange {
                    line,
                    start_column: utf16_column_to_char(line_text, start),
                    end_column: utf16_column_to_char(line_text, end),
                })
            });
            Some(LspCompletion {
                label: cap_display(&label, 500),
                detail: item
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(|detail| cap_display(detail, DISPLAY_TEXT_LIMIT)),
                kind: completion_kind(item.get("kind").and_then(Value::as_u64)),
                insert_text,
                range,
            })
        })
        .collect()
}

pub(super) fn hover_text(contents: &Value) -> Option<String> {
    match contents {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let joined: Vec<String> = parts.iter().filter_map(hover_text).collect();
            (!joined.is_empty()).then(|| joined.join("\n\n"))
        }
        Value::Object(_) => {
            if let Some(value) = contents.get("value").and_then(Value::as_str) {
                /* MarkedString { language, value } renders as a
                 * fenced block in markdown hovers. */
                if let Some(language) = contents.get("language").and_then(Value::as_str) {
                    return Some(format!("```{language}\n{value}\n```"));
                }
                return Some(value.to_owned());
            }
            None
        }
        _ => None,
    }
}

pub(super) fn normalize_hover(result: &Value) -> Option<LspHover> {
    let text = hover_text(result.get("contents")?)?;
    let text = cap_display(text.trim(), 16_384);
    (!text.is_empty()).then_some(LspHover { text })
}

/// Definition and reference targets, capped. `current` is
/// the requesting document's path and in-memory text: its
/// locations convert and preview against the text being
/// edited, not the stale copy on disk. Other targets read
/// from disk once per path: regular files only, a bounded
/// scan, and only the lines a location actually references
/// are retained, under a total cache budget across every
/// target, so `LOCATION_LIMIT` distinct large files cannot
/// multiply into an unbounded cache.
pub(super) fn normalize_locations(
    result: &Value,
    current: Option<(&Path, &str)>,
) -> Vec<LspLocation> {
    use std::collections::{BTreeSet, HashMap};

    struct Target {
        path: PathBuf,
        line: usize,
        character: usize,
        end_line: usize,
        end_character: usize,
    }

    let empty: &[Value] = &[];
    let items: &[Value] = match result {
        Value::Array(items) => items,
        Value::Object(_) => std::slice::from_ref(result),
        _ => empty,
    };
    let targets: Vec<Target> = items
        .iter()
        .take(LOCATION_LIMIT)
        .filter_map(|item| {
            /* Location { uri, range } or LocationLink
             * { targetUri, targetSelectionRange }. */
            let uri = item
                .get("uri")
                .or_else(|| item.get("targetUri"))?
                .as_str()?;
            let range = item
                .get("range")
                .or_else(|| item.get("targetSelectionRange"))
                .or_else(|| item.get("targetRange"))?;
            let (line, character) = position_parts(range.get("start"))?;
            let (end_line, end_character) =
                position_parts(range.get("end")).unwrap_or((line, character));
            Some(Target {
                path: uri_to_path(uri)?,
                line,
                character,
                end_line,
                end_character,
            })
        })
        .collect();
    /* Needed lines per path, in first-appearance order so
     * budget exhaustion is deterministic. */
    let mut order: Vec<PathBuf> = Vec::new();
    let mut needed: HashMap<PathBuf, BTreeSet<usize>> = HashMap::new();
    for target in &targets {
        if !needed.contains_key(&target.path) {
            order.push(target.path.clone());
        }
        let lines = needed.entry(target.path.clone()).or_default();
        lines.insert(target.line);
        lines.insert(target.end_line);
    }
    let mut cache: HashMap<PathBuf, HashMap<usize, String>> = HashMap::new();
    let mut cached_bytes = 0_usize;
    let mut scan_budget = LOCATION_SCAN_BYTES_LIMIT;
    /* The requesting document wins the cache budget first:
     * its locations are the ones being edited. Only its
     * referenced lines are copied, never the whole text. */
    if let Some((path, text)) = current {
        if let Some(lines) = needed.get(path) {
            let entry = cache.entry(path.to_path_buf()).or_default();
            for (index, line) in text.lines().enumerate() {
                if lines.contains(&index)
                    && cached_bytes.saturating_add(line.len()) <= LOCATION_CACHE_BYTES_LIMIT
                {
                    cached_bytes += line.len();
                    entry.insert(index, line.to_owned());
                }
            }
        }
    }
    for path in &order {
        if current.is_some_and(|(current_path, _)| current_path == path) {
            continue;
        }
        let entry = cache.entry(path.clone()).or_default();
        cache_needed_lines(
            path,
            &needed[path],
            entry,
            &mut cached_bytes,
            &mut scan_budget,
        );
    }
    targets
        .into_iter()
        .map(|target| {
            let lines = cache.get(&target.path);
            let line_text = lines.and_then(|lines| lines.get(&target.line));
            let end_text = lines.and_then(|lines| lines.get(&target.end_line));
            /* Unreadable or uncached target: keep the raw
             * column rather than clamping it to an empty
             * line. */
            let convert = |text: Option<&String>, column: usize| {
                text.map_or(column, |text| utf16_column_to_char(text, column))
            };
            LspLocation {
                path: target.path.display().to_string(),
                line: target.line,
                column: convert(line_text, target.character),
                end_line: target.end_line,
                end_column: convert(end_text, target.end_character),
                preview: line_text
                    .map(|text| cap_display(text.trim(), 160))
                    .filter(|text| !text.is_empty()),
            }
        })
        .collect()
}

/// Reads only `needed` lines of one target file into `cache`,
/// charging retained text to `cached_bytes` (capped at
/// `LOCATION_CACHE_BYTES_LIMIT` across all targets) and
/// every byte scanned to `scan_budget`. Anything else -- a
/// non-regular file, a file past the sync cap, invalid
/// UTF-8, a line that does not fit the remaining cache
/// budget -- leaves the line uncached, and its location
/// keeps the raw column.
pub(super) fn cache_needed_lines(
    path: &Path,
    needed: &std::collections::BTreeSet<usize>,
    cache: &mut std::collections::HashMap<usize, String>,
    cached_bytes: &mut usize,
    scan_budget: &mut usize,
) {
    use std::io::{BufRead, BufReader, Read};

    let Some(&last_needed) = needed.iter().next_back() else {
        return;
    };
    /* Regular files only: a FIFO or device at a target URI
     * (/dev/zero) must not be opened, let alone read. A
     * target past the sync cap is not scanned either. */
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    if !metadata.is_file() || metadata.len() > u64::try_from(MAX_SYNC_BYTES).unwrap_or(u64::MAX) {
        return;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return;
    };
    /* Re-check the opened file, and bound the read itself:
     * the path may have been swapped or grown since the
     * metadata check. */
    match file.metadata() {
        Ok(opened) if opened.is_file() => {}
        _ => return,
    }
    let allowance = (*scan_budget).min(MAX_SYNC_BYTES);
    if allowance == 0 {
        return;
    }
    let mut reader = BufReader::new(file.take(u64::try_from(allowance).unwrap_or(u64::MAX)));
    let mut buffer = String::new();
    let mut scanned = 0_usize;
    let mut index = 0_usize;
    let mut retained: Vec<usize> = Vec::new();
    let mut retained_bytes = 0_usize;
    loop {
        buffer.clear();
        match reader.read_line(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                scanned = scanned.saturating_add(read);
                *scan_budget = scan_budget.saturating_sub(read);
                /* A final line cut short by the scan bound is
                 * not the line the server meant; do not cache
                 * a prefix as if it were whole. */
                let complete = buffer.ends_with('\n') || scanned < allowance;
                if complete && needed.contains(&index) {
                    let text = buffer.strip_suffix('\n').unwrap_or(&buffer);
                    let text = text.strip_suffix('\r').unwrap_or(text);
                    if cached_bytes.saturating_add(text.len()) <= LOCATION_CACHE_BYTES_LIMIT {
                        *cached_bytes += text.len();
                        retained_bytes += text.len();
                        retained.push(index);
                        cache.insert(index, text.to_owned());
                    }
                }
                if index >= last_needed {
                    break;
                }
                index += 1;
            }
            Err(_) => {
                /* Invalid UTF-8 or an IO error: the target is
                 * unreadable, not half-readable. Drop what
                 * was retained for it and refund the budget. */
                for line in retained {
                    cache.remove(&line);
                }
                *cached_bytes = cached_bytes.saturating_sub(retained_bytes);
                return;
            }
        }
    }
}

/// `file://` URI for a path, through the url crate: percent
/// encoding and Windows drive handling are its job, not ours.
pub(super) fn path_to_uri(path: &Path) -> String {
    url::Url::from_file_path(path).map_or_else(
        |()| format!("file://{}", path.display()),
        |uri| uri.to_string(),
    )
}

pub(super) fn uri_to_path(uri: &str) -> Option<PathBuf> {
    url::Url::parse(uri).ok()?.to_file_path().ok()
}
