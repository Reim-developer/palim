use serde_json::{json, Value};

use super::actions::{normalize_code_actions, normalize_resolved_action};
use super::edit::normalize_workspace_edit;
use super::manager::LspManager;
use super::normalize::{
    cap_display, char_column_to_utf16, normalize_locations, path_to_uri, position_parts,
    utf16_column_to_char,
};
use super::signature::normalize_signature_help;
use super::types::{
    LspCodeAction, LspLocation, LspPrepareRename, LspSignatureHelp, LspWorkspaceEdit, Snapshot,
};

/// A selection (or cursor) range for code actions, in editor
/// columns with the line text each end converts against.
pub struct CodeActionRange {
    pub start_line: usize,
    pub start_column: usize,
    pub start_text: String,
    pub end_line: usize,
    pub end_column: usize,
    pub end_text: String,
}

impl LspManager {
    /// Whether the symbol at a position can be renamed, and
    /// the span it occupies. `None` covers both "not
    /// renamable" and servers using the default identifier
    /// behavior; the rename request itself is the authority.
    pub fn prepare_rename(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Option<LspPrepareRename>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/prepareRename",
            &json!({}),
        )?;
        if result.is_null() || result.get("defaultBehavior").is_some() {
            return Ok(None);
        }
        let range = result.get("range").unwrap_or(&result);
        let Some((start_line, start)) = position_parts(range.get("start")) else {
            return Ok(None);
        };
        let Some((end_line, end)) = position_parts(range.get("end")) else {
            return Ok(None);
        };
        /* The placeholder span is on the cursor line for any
         * identifier; convert both ends against it. */
        Ok(Some(LspPrepareRename {
            line: start_line,
            column: utf16_column_to_char(line_text, start),
            end_line,
            end_column: utf16_column_to_char(line_text, end),
            placeholder: result
                .get("placeholder")
                .and_then(Value::as_str)
                .map(|text| cap_display(text, 500)),
        }))
    }

    /// Renames the symbol at a position across the workspace.
    /// The returned edit is applied by the caller, never here:
    /// applying needs the open documents, which the manager
    /// does not own.
    pub fn rename(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
        new_name: &str,
    ) -> Result<LspWorkspaceEdit, String> {
        if new_name.is_empty()
            || new_name
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
        {
            return Err("new name must be one identifier without spaces".to_owned());
        }
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/rename",
            &json!({ "newName": new_name }),
        )?;
        if result.is_null() {
            return Err("this symbol cannot be renamed here".to_owned());
        }
        normalize_workspace_edit(&result)
    }

    /// Every reference to the symbol at a position, capped,
    /// declaration included.
    pub fn references(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Vec<LspLocation>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/references",
            &json!({ "context": { "includeDeclaration": true } }),
        )?;
        Ok(normalize_locations(
            &result,
            Some((&snapshot.path, &snapshot.text)),
        ))
    }

    /// Code actions for a range. Diagnostics overlapping the
    /// range go back to the server in the context, which is
    /// what quick fixes key on; they are capped like every
    /// other payload.
    pub fn code_actions(
        &self,
        snapshot: &Snapshot,
        range: &CodeActionRange,
    ) -> Result<Vec<LspCodeAction>, String> {
        self.sync(snapshot)?;
        let (server, _) = self.server_for(&snapshot.path)?;
        let start = (
            range.start_line,
            char_column_to_utf16(&range.start_text, range.start_column),
        );
        let end = (
            range.end_line,
            char_column_to_utf16(&range.end_text, range.end_column),
        );
        let diagnostics: Vec<Value> = server
            .diagnostics
            .lock()
            .ok()
            .and_then(|stored| stored.get(&path_to_uri(&snapshot.path)).cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|diagnostic| {
                let Some(diagnostic_range) = diagnostic.get("range") else {
                    return false;
                };
                let (Some(diagnostic_start), Some(diagnostic_end)) = (
                    position_parts(diagnostic_range.get("start")),
                    position_parts(diagnostic_range.get("end")),
                ) else {
                    return false;
                };
                diagnostic_start <= end && start <= diagnostic_end
            })
            .take(20)
            .collect();
        let result = server.request(
            "textDocument/codeAction",
            &json!({
                "textDocument": { "uri": path_to_uri(&snapshot.path) },
                "range": {
                    "start": { "line": start.0, "character": start.1 },
                    "end": { "line": end.0, "character": end.1 },
                },
                "context": { "diagnostics": diagnostics, "triggerKind": 1 },
            }),
        )?;
        Ok(normalize_code_actions(&result))
    }

    /// Resolves a code action's edit on demand. The whole
    /// action goes back, edit and command included: servers
    /// may key resolution on fields beyond `data`, and
    /// dropping the command here would lose that half of
    /// the action. The answer is normalized like a fresh
    /// action.
    pub fn resolve_code_action(
        &self,
        snapshot: &Snapshot,
        action: &LspCodeAction,
    ) -> Result<LspCodeAction, String> {
        self.sync(snapshot)?;
        let (server, _) = self.server_for(&snapshot.path)?;
        let result = server.request("codeAction/resolve", &code_action_json(action))?;
        normalize_resolved_action(&result)
            .ok_or_else(|| "language server returned a malformed code action".to_owned())
    }

    /// Executes a code-action command. Edits the server sends
    /// back through `workspace/applyEdit` are normalized and
    /// handed to `apply`; the server is told the truth about
    /// whether each one landed.
    pub fn execute_command(
        &self,
        snapshot: &Snapshot,
        command: &str,
        arguments: Option<&Value>,
        apply: &mut dyn FnMut(&LspWorkspaceEdit) -> Result<(), String>,
    ) -> Result<(), String> {
        self.sync(snapshot)?;
        let (server, _) = self.server_for(&snapshot.path)?;
        server.request_with_apply_edit(
            "workspace/executeCommand",
            &json!({
                "command": command,
                "arguments": arguments.cloned().unwrap_or_else(|| json!([])),
            }),
            &mut |raw_edit| {
                let edit = normalize_workspace_edit(raw_edit)?;
                apply(&edit)
            },
        )?;
        Ok(())
    }

    /// Signature help at a call site, or `None` outside one.
    pub fn signature_help(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Option<LspSignatureHelp>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/signatureHelp",
            &json!({ "context": { "triggerKind": 1, "isRetrigger": false } }),
        )?;
        Ok(normalize_signature_help(&result))
    }

    pub fn definition(
        &self,
        snapshot: &Snapshot,
        line: usize,
        column: usize,
        line_text: &str,
    ) -> Result<Vec<LspLocation>, String> {
        let result = self.position_request(
            snapshot,
            line,
            column,
            line_text,
            "textDocument/definition",
            &json!({}),
        )?;
        Ok(normalize_locations(
            &result,
            Some((&snapshot.path, &snapshot.text)),
        ))
    }
}

/// A code action back in protocol shape for
/// `codeAction/resolve`. The edit returns as `documentChanges`
/// so each file keeps the version it was computed against.
fn code_action_json(action: &LspCodeAction) -> Value {
    let edit = action.edit.as_ref().map(|edit| {
        json!({
            "documentChanges": edit.files.iter().map(|file| json!({
                "textDocument": {
                    "uri": path_to_uri(std::path::Path::new(&file.path)),
                    "version": file.expected_version,
                },
                "edits": file.edits.iter().map(|text_edit| json!({
                    "range": {
                        "start": { "line": text_edit.line, "character": text_edit.column },
                        "end": { "line": text_edit.end_line, "character": text_edit.end_column },
                    },
                    "newText": text_edit.new_text,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })
    });
    let command = action.command.as_ref().map(|command| {
        json!({
            "title": command.title,
            "command": command.command,
            "arguments": command.arguments,
        })
    });
    json!({
        "title": action.title,
        "kind": action.kind,
        "isPreferred": action.is_preferred,
        "edit": edit,
        "command": command,
        "data": action.data,
    })
}
