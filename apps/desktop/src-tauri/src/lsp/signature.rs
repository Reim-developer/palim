use serde_json::Value;

use super::normalize::{cap_display, documentation_text, utf16_column_to_char};
use super::types::{LspParameter, LspSignature, LspSignatureHelp};
use super::{PARAMETER_LIMIT, SIGNATURE_LIMIT};

/// Character span of a parameter inside its signature label.
/// The server sends either the parameter text (found in the
/// label after the previous parameter, so repeated types do
/// not all highlight the first) or UTF-16 offsets into the
/// label, converted to character offsets here.
fn parameter_span(
    label: &str,
    parameter: &Value,
    search_from: usize,
) -> (String, Option<usize>, Option<usize>) {
    match parameter.get("label") {
        Some(Value::Array(offsets)) if offsets.len() == 2 => {
            let start = offsets[0].as_u64().and_then(|v| usize::try_from(v).ok());
            let end = offsets[1].as_u64().and_then(|v| usize::try_from(v).ok());
            if let (Some(start), Some(end)) = (start, end) {
                let start = utf16_column_to_char(label, start);
                let end = utf16_column_to_char(label, end);
                if start < end && end <= label.chars().count() {
                    let text: String = label.chars().skip(start).take(end - start).collect();
                    return (cap_display(&text, 500), Some(start), Some(end));
                }
            }
            (String::new(), None, None)
        }
        Some(Value::String(text)) => {
            let text = cap_display(text, 500);
            let haystack: String = label.chars().skip(search_from).collect();
            match haystack.find(&text) {
                Some(byte_index) if !text.is_empty() => {
                    let start = search_from + haystack[..byte_index].chars().count();
                    let end = start + text.chars().count();
                    (text, Some(start), Some(end))
                }
                _ => (text, None, None),
            }
        }
        _ => (String::new(), None, None),
    }
}

fn normalize_signature(value: &Value) -> Option<LspSignature> {
    let label = value.get("label")?.as_str()?;
    if label.trim().is_empty() {
        return None;
    }
    let label = cap_display(label, 2000);
    let mut parameters = Vec::new();
    let mut search_from = 0_usize;
    if let Some(items) = value.get("parameters").and_then(Value::as_array) {
        for item in items.iter().take(PARAMETER_LIMIT) {
            let (text, start, end) = parameter_span(&label, item, search_from);
            if let Some(end) = end {
                search_from = end;
            }
            parameters.push(LspParameter {
                label: text,
                start,
                end,
                documentation: documentation_text(item.get("documentation")),
            });
        }
    }
    Some(LspSignature {
        label,
        documentation: documentation_text(value.get("documentation")),
        parameters,
    })
}

/// Signature help, capped, with active indices clamped: a
/// server pointing past its own list must not blank the UI.
pub(super) fn normalize_signature_help(result: &Value) -> Option<LspSignatureHelp> {
    let items = result.get("signatures")?.as_array()?;
    let signatures: Vec<LspSignature> = items
        .iter()
        .take(SIGNATURE_LIMIT)
        .filter_map(normalize_signature)
        .collect();
    if signatures.is_empty() {
        return None;
    }
    let active_signature = result
        .get("activeSignature")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
        .min(signatures.len() - 1);
    /* The per-signature active parameter wins over the
     * top-level one when the server sends both. */
    let parameter_count = signatures[active_signature].parameters.len();
    let raw_active = items
        .get(active_signature)
        .and_then(|signature| signature.get("activeParameter"))
        .or_else(|| result.get("activeParameter"));
    /* An explicit null means no parameter is active. */
    let active_parameter = match raw_active {
        Some(Value::Null) => None,
        other => Some(
            other
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(0),
        ),
    };
    Some(LspSignatureHelp {
        signatures,
        active_signature,
        active_parameter: active_parameter
            .filter(|_| parameter_count > 0)
            .map(|active| active.min(parameter_count - 1)),
    })
}
