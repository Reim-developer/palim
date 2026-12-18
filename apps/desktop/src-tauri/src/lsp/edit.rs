use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::normalize::{cap_display, position_parts, uri_to_path};
use super::types::{LspFileEdits, LspTextEdit, LspWorkspaceEdit};
use super::{EDIT_FILE_LIMIT, EDIT_LIMIT, EDIT_TEXT_BYTES_LIMIT, OPAQUE_JSON_BYTES_LIMIT};

/// One server text edit, or `None` when its shape is wrong.
/// Columns stay in UTF-16 code units; see `LspTextEdit`.
fn normalize_text_edit(value: &Value) -> Option<LspTextEdit> {
    let range = value.get("range")?;
    let (line, column) = position_parts(range.get("start"))?;
    let (end_line, end_column) = position_parts(range.get("end"))?;
    if (end_line, end_column) < (line, column) {
        return None;
    }
    let new_text = value
        .get("newText")?
        .as_str()?
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    Some(LspTextEdit {
        line,
        column,
        end_line,
        end_column,
        new_text,
    })
}

/// Identity of a path for duplicate and containment checks:
/// canonical where the filesystem allows (symlinks resolved),
/// else the canonical form of the longest existing ancestor
/// plus the remaining components, lexically normalized. Two
/// spellings of one file must compare equal, or a server
/// could list it twice and have both halves applied against
/// the same original ranges. The ancestor step matters where
/// a prefix is itself a symlink (`/tmp` on macOS): a purely
/// lexical fallback for `/tmp/sub/../a.py` would not match
/// the canonical-parent key of `/tmp/a.py`. Windows paths
/// compare case-insensitively.
pub fn canonical_path_key(path: &Path) -> PathBuf {
    let resolved = path.canonicalize().unwrap_or_else(|_| {
        /* Walk the original path, not a lexically
         * normalized one: a `..` after a symlinked
         * component must resolve through the link target,
         * which canonicalizing the longest existing
         * ancestor (possibly ending in `..`) does. The
         * remaining suffix then normalizes against that
         * canonical ancestor, so a nonexistent intermediate
         * (`/tmp/sub/../a.py`) still keys with `/tmp/a.py`. */
        let mut ancestor = path;
        loop {
            if let Ok(canonical) = ancestor.canonicalize() {
                let suffix = path.strip_prefix(ancestor).unwrap_or(path);
                return lexical_normalize(&canonical.join(suffix));
            }
            match ancestor.parent() {
                Some(parent) => ancestor = parent,
                None => return lexical_normalize(path),
            }
        }
    });
    if cfg!(windows) {
        PathBuf::from(resolved.display().to_string().to_lowercase())
    } else {
        resolved
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Accumulates edits per file under the shared caps. Any
/// breach refuses the whole edit: a truncated rename would
/// leave the code inconsistent, which is worse than none.
/// A file listed twice is refused rather than merged: both
/// entries' ranges describe the same original text, and
/// merging would apply them as if they were one list the
/// server had validated together, which it never did.
#[derive(Default)]
struct EditBuilder {
    files: Vec<LspFileEdits>,
    seen: HashSet<PathBuf>,
    edits: usize,
    text_bytes: usize,
}

impl EditBuilder {
    fn add(
        &mut self,
        path: &Path,
        expected_version: Option<i64>,
        edits: &[Value],
    ) -> Result<(), String> {
        if edits.is_empty() {
            return Ok(());
        }
        if !self.seen.insert(canonical_path_key(path)) {
            return Err(format!(
                "language server edit lists {} twice; refused",
                path.display()
            ));
        }
        if self.files.len() >= EDIT_FILE_LIMIT {
            return Err(format!(
                "language server edit touches over {EDIT_FILE_LIMIT} files; refused"
            ));
        }
        self.files.push(LspFileEdits {
            path: path.display().to_string(),
            edits: Vec::new(),
            expected_version,
        });
        let slot = self.files.len() - 1;
        for value in edits {
            let edit = normalize_text_edit(value)
                .ok_or_else(|| "language server sent a malformed text edit".to_owned())?;
            self.edits += 1;
            self.text_bytes = self.text_bytes.saturating_add(edit.new_text.len());
            if self.edits > EDIT_LIMIT || self.text_bytes > EDIT_TEXT_BYTES_LIMIT {
                return Err("language server edit is too large; refused".to_owned());
            }
            self.files[slot].edits.push(edit);
        }
        Ok(())
    }
}

/// Normalizes a `WorkspaceEdit` in either shape (`changes`
/// map or `documentChanges` list). When both are present,
/// `documentChanges` wins and `changes` is ignored, as the
/// protocol specifies: servers that send both mean the
/// versioned list, and applying both would double-apply.
/// File create, rename, and delete operations are refused
/// explicitly: Palim does not advertise them, and applying
/// the text edits without them would corrupt the result.
/// A `null` edit is empty.
pub(super) fn normalize_workspace_edit(result: &Value) -> Result<LspWorkspaceEdit, String> {
    let mut builder = EditBuilder::default();
    if result.is_null() {
        return Ok(LspWorkspaceEdit::default());
    }
    let document_changes = match result.get("documentChanges") {
        Some(value) if !value.is_null() => Some(
            value
                .as_array()
                .ok_or_else(|| "language server sent a malformed workspace edit".to_owned())?,
        ),
        _ => None,
    };
    if let Some(document_changes) = document_changes {
        if document_changes.len() > EDIT_FILE_LIMIT {
            return Err(format!(
                "language server edit touches over {EDIT_FILE_LIMIT} files; refused"
            ));
        }
        for change in document_changes {
            if change.get("kind").is_some() {
                return Err("language server edit creates, renames, or deletes files, \
                     which Palim does not apply"
                    .to_owned());
            }
            let document = change
                .get("textDocument")
                .ok_or_else(|| "language server sent a malformed workspace edit".to_owned())?;
            let uri = document
                .get("uri")
                .and_then(Value::as_str)
                .ok_or_else(|| "language server sent a malformed workspace edit".to_owned())?;
            let path = uri_to_path(uri).ok_or_else(|| {
                format!(
                    "language server edit targets a non-file URI: {}",
                    cap_display(uri, 200)
                )
            })?;
            /* The version the ranges were computed against.
             * Null or absent means the server made no claim;
             * anything else malformed refuses the edit rather
             * than dropping the guard silently. */
            let expected_version =
                match document.get("version") {
                    None | Some(Value::Null) => None,
                    Some(version) => Some(version.as_i64().ok_or_else(|| {
                        "language server sent a malformed workspace edit".to_owned()
                    })?),
                };
            let edits = change
                .get("edits")
                .and_then(Value::as_array)
                .ok_or_else(|| "language server sent a malformed workspace edit".to_owned())?;
            builder.add(&path, expected_version, edits)?;
        }
        return Ok(LspWorkspaceEdit {
            files: builder.files,
        });
    }
    if let Some(changes) = result.get("changes").filter(|changes| !changes.is_null()) {
        let changes = changes
            .as_object()
            .ok_or_else(|| "language server sent a malformed workspace edit".to_owned())?;
        if changes.len() > EDIT_FILE_LIMIT {
            return Err(format!(
                "language server edit touches over {EDIT_FILE_LIMIT} files; refused"
            ));
        }
        for (uri, edits) in changes {
            let path = uri_to_path(uri).ok_or_else(|| {
                format!(
                    "language server edit targets a non-file URI: {}",
                    cap_display(uri, 200)
                )
            })?;
            let edits = edits
                .as_array()
                .ok_or_else(|| "language server sent a malformed workspace edit".to_owned())?;
            builder.add(&path, None, edits)?;
        }
    }
    Ok(LspWorkspaceEdit {
        files: builder.files,
    })
}

/// Re-checks a workspace edit that crossed IPC from the
/// frontend before it is applied. The frontend treats edits
/// as opaque, but the apply command must not trust that.
pub fn validate_workspace_edit(edit: &LspWorkspaceEdit) -> Result<(), String> {
    if edit.files.len() > EDIT_FILE_LIMIT {
        return Err(format!(
            "edit touches over {EDIT_FILE_LIMIT} files; refused"
        ));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut edits = 0_usize;
    let mut text_bytes = 0_usize;
    for file in &edit.files {
        let path = Path::new(&file.path);
        if !path.is_absolute() {
            return Err(format!("edit path is not absolute: {}", file.path));
        }
        /* Canonical, not textual: `/ws/a.py` and
         * `/ws/./a.py` (or a symlinked spelling) are one
         * file listed twice. */
        let key = canonical_path_key(path);
        if seen.contains(&key) {
            return Err(format!("edit lists {} twice; refused", file.path));
        }
        seen.push(key);
        for text_edit in &file.edits {
            if (text_edit.end_line, text_edit.end_column) < (text_edit.line, text_edit.column) {
                return Err(format!("edit range in {} runs backwards", file.path));
            }
            edits += 1;
            text_bytes = text_bytes.saturating_add(text_edit.new_text.len());
            if edits > EDIT_LIMIT || text_bytes > EDIT_TEXT_BYTES_LIMIT {
                return Err("edit is too large; refused".to_owned());
            }
        }
    }
    Ok(())
}

/// Opaque server JSON (code-action `data`, command
/// `arguments`) that may cross IPC and come back. Past the
/// cap it is dropped and the action reports why, instead of
/// ferrying an unbounded payload through the webview.
pub(super) fn bounded_opaque(value: Option<&Value>) -> Option<Value> {
    let value = value?;
    if value.is_null() {
        return None;
    }
    let size = serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len());
    (size <= OPAQUE_JSON_BYTES_LIMIT).then(|| value.clone())
}
