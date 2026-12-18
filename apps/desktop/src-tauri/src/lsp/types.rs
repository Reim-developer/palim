use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Server state for the status bar. `state` is one of `ready`,
/// `starting`, `unavailable`, `unsupported`.
#[derive(Serialize, Clone)]
pub struct LspStatus {
    pub state: String,
    pub server: Option<String>,
    pub language: Option<String>,
    pub message: String,
}

impl LspStatus {
    pub(super) fn unsupported() -> Self {
        Self {
            state: "unsupported".to_owned(),
            server: None,
            language: None,
            message: String::new(),
        }
    }
}

/// One diagnostic in editor columns.
#[derive(Serialize, Clone, Debug)]
pub struct LspDiagnostic {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    /// `error`, `warning`, or `info`.
    pub severity: String,
    pub message: String,
    pub source: Option<String>,
}

/// One completion candidate. `range` is the span the insert text
/// replaces, in editor columns on `line`, when the server gave a
/// text edit.
#[derive(Serialize, Clone)]
pub struct LspCompletion {
    pub label: String,
    pub detail: Option<String>,
    pub kind: Option<String>,
    pub insert_text: String,
    pub range: Option<LspRange>,
}

#[derive(Serialize, Clone)]
pub struct LspRange {
    pub line: usize,
    pub start_column: usize,
    pub end_column: usize,
}

/// Hover text, markdown as the server sent it.
#[derive(Serialize, Clone)]
pub struct LspHover {
    pub text: String,
}

/// One definition or reference target in editor columns.
/// `preview` is the target line, trimmed and capped, for list
/// display; it is not part of the location identity.
#[derive(Serialize, Clone)]
pub struct LspLocation {
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub preview: Option<String>,
}

/// The span a rename would replace, in editor columns, with
/// the current name when the server supplied one.
#[derive(Serialize, Clone)]
pub struct LspPrepareRename {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub placeholder: Option<String>,
}

/// One text replacement inside a workspace edit. Columns are
/// UTF-16 code units, exactly as the server sent them: the
/// edit is opaque to the frontend and is converted against
/// each target document's current text when it is applied, so
/// a dirty open document is never converted against the stale
/// copy on disk.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LspTextEdit {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub new_text: String,
}

/// Every replacement for one file in a workspace edit.
/// `expected_version` is the document version the server
/// computed the edits against (`documentChanges` only; the
/// `changes` shape carries none). When present, applying
/// refuses if the document has since synced at a different
/// version: the ranges describe text that no longer exists.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LspFileEdits {
    pub path: String,
    pub edits: Vec<LspTextEdit>,
    #[serde(default)]
    pub expected_version: Option<i64>,
}

/// A server workspace edit (rename, code action), normalized
/// and bounded. Apply it through the apply command; do not
/// interpret the ranges elsewhere.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct LspWorkspaceEdit {
    pub files: Vec<LspFileEdits>,
}

/// A server command attached to a code action. `arguments`
/// is opaque JSON handed back to the server unchanged.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LspCommand {
    pub title: String,
    pub command: String,
    pub arguments: Option<serde_json::Value>,
}

/// One code action. `edit` and `command` may both be
/// present, and then both run, edit first, as the protocol
/// specifies; a resolvable `data` payload may stand in for
/// an edit not yet computed. An action Palim cannot run in
/// full carries `disabled_reason` instead of running the
/// half that happened to parse.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LspCodeAction {
    pub title: String,
    pub kind: Option<String>,
    pub is_preferred: bool,
    pub edit: Option<LspWorkspaceEdit>,
    pub command: Option<LspCommand>,
    pub data: Option<serde_json::Value>,
    pub disabled_reason: Option<String>,
}

/// One signature parameter. `start` and `end` are character
/// offsets into the signature label, for highlighting the
/// active parameter; both are `None` when the label does not
/// contain the parameter text.
#[derive(Serialize, Clone)]
pub struct LspParameter {
    pub label: String,
    pub start: Option<usize>,
    pub end: Option<usize>,
    pub documentation: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct LspSignature {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<LspParameter>,
}

/// Signature help at a call site, with the active signature
/// and parameter already clamped into range.
#[derive(Serialize, Clone)]
pub struct LspSignatureHelp {
    pub signatures: Vec<LspSignature>,
    pub active_signature: usize,
    pub active_parameter: Option<usize>,
}

/// What applying a workspace edit did. Open files stay dirty
/// in the editor; `saved_files` counts files that were not
/// open and were written to disk.
#[derive(Serialize, Clone, Default)]
pub struct LspApplySummary {
    pub files: usize,
    pub edits: usize,
    pub saved_files: usize,
}

/// A document snapshot handed to the manager for syncing.
pub struct Snapshot {
    pub path: PathBuf,
    pub text: String,
}
