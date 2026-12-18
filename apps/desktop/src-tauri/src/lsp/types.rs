use std::path::PathBuf;

use serde::Serialize;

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

/// One definition target in editor columns.
#[derive(Serialize, Clone)]
pub struct LspLocation {
    pub path: String,
    pub line: usize,
    pub column: usize,
}

/// A document snapshot handed to the manager for syncing.
pub struct Snapshot {
    pub path: PathBuf,
    pub text: String,
}
