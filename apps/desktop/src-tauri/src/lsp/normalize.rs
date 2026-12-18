use std::path::{Path, PathBuf};

use serde_json::Value;

use super::types::{LspCompletion, LspDiagnostic, LspHover, LspLocation, LspRange};
use super::COMPLETION_LIMIT;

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

pub(super) fn normalize_diagnostic(
    diagnostic: &Value,
    line_text: &dyn Fn(usize) -> String,
) -> Option<LspDiagnostic> {
    let range = diagnostic.get("range")?;
    let (line, start) = position_parts(range.get("start"))?;
    let (end_line, end) = position_parts(range.get("end"))?;
    let severity = match diagnostic.get("severity").and_then(Value::as_u64) {
        Some(1) => "error",
        Some(2) => "warning",
        _ => "info",
    };
    let mut message = diagnostic
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if let Some(code) = diagnostic.get("code") {
        let code = match code {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        if !code.is_empty() {
            message = format!("{message} ({code})");
        }
    }
    Some(LspDiagnostic {
        line,
        column: utf16_column_to_char(&line_text(line), start),
        end_line,
        end_column: utf16_column_to_char(&line_text(end_line), end),
        severity: severity.to_owned(),
        message,
        source: diagnostic
            .get("source")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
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
                .unwrap_or(&label)
                .to_owned();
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
                label,
                detail: item
                    .get("detail")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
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
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(LspHover { text })
}

/// Most definition targets reported; a server returning more
/// is malfunctioning, and each target costs a file read.
const LOCATION_LIMIT: usize = 100;

pub(super) fn normalize_locations(result: &Value) -> Vec<LspLocation> {
    let empty: &[Value] = &[];
    let items: &[Value] = match result {
        Value::Array(items) => items,
        Value::Object(_) => std::slice::from_ref(result),
        _ => empty,
    };
    /* Target files are read once per path, not once per
     * location in that file. */
    let mut file_lines: std::collections::HashMap<PathBuf, Option<Vec<String>>> =
        std::collections::HashMap::new();
    items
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
            let path = uri_to_path(uri)?;
            /* Convert against the target line on disk; the
             * document may not be open yet. */
            let line_text = file_lines
                .entry(path.clone())
                .or_insert_with(|| {
                    std::fs::read_to_string(&path)
                        .ok()
                        .map(|text| text.lines().map(str::to_owned).collect())
                })
                .as_ref()
                .and_then(|lines| lines.get(line).cloned());
            Some(LspLocation {
                path: path.display().to_string(),
                line,
                /* Unreadable target: keep the raw column rather
                 * than clamping it to an empty line. */
                column: line_text.map_or(character, |text| utf16_column_to_char(&text, character)),
            })
        })
        .collect()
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
