use std::path::{Path, PathBuf};

use palim_core::{Document, Edit};

use crate::commands::settings::same_path;
use crate::lsp::{self, LspApplySummary, LspWorkspaceEdit};
use crate::state::{lock, Documents, EditorState};

/// A workspace edit ready to land: every file validated
/// against its current text, nothing applied yet.
enum PreparedFile {
    Open {
        id: u64,
        transaction: Vec<Edit>,
        edits: usize,
    },
    Closed {
        path: PathBuf,
        document: Box<Document>,
        transaction: Vec<Edit>,
        edits: usize,
    },
}

impl PreparedFile {
    const fn edits(&self) -> usize {
        match self {
            Self::Open { edits, .. } | Self::Closed { edits, .. } => *edits,
        }
    }
}

/// What landed, and which open documents changed so the
/// caller can re-sync them to their language server.
pub struct ApplyOutcome {
    pub summary: LspApplySummary,
    pub open_ids: Vec<u64>,
}

/// Validates every file against its current text without
/// applying anything.
fn prepare_files(
    documents: &mut crate::state::Documents,
    edit: &LspWorkspaceEdit,
) -> Result<Vec<PreparedFile>, String> {
    let mut prepared: Vec<PreparedFile> = Vec::new();
    for file in &edit.files {
        if file.edits.is_empty() {
            continue;
        }
        let path = Path::new(&file.path);
        let open_id = documents.order.iter().copied().find(|id| {
            documents
                .by_id
                .get(id)
                .and_then(|open| {
                    if open.image.is_some() {
                        None
                    } else {
                        open.document.path()
                    }
                })
                .is_some_and(|open_path| same_path(open_path, path))
        });
        if let Some(id) = open_id {
            let open = documents.get_mut(id)?;
            let (transaction, edits) = lsp::prepare_edits(&mut open.document, &file.edits)
                .map_err(|error| format!("{}: {error}", file.path))?;
            if edits > 0 {
                prepared.push(PreparedFile::Open {
                    id,
                    transaction,
                    edits,
                });
            }
        } else {
            let mut document =
                Document::open(path).map_err(|error| format!("{}: {error}", file.path))?;
            if document.has_journaled_edits() || document.recovery().conflict {
                return Err(format!(
                    "{} has unsaved recovered edits; open it and apply the change there",
                    file.path
                ));
            }
            if document.had_decode_errors() {
                return Err(format!(
                    "{} does not decode cleanly; open it and apply the change there",
                    file.path
                ));
            }
            let (transaction, edits) = lsp::prepare_edits(&mut document, &file.edits)
                .map_err(|error| format!("{}: {error}", file.path))?;
            if edits > 0 {
                prepared.push(PreparedFile::Closed {
                    path: path.to_path_buf(),
                    document: Box::new(document),
                    transaction,
                    edits,
                });
            }
        }
    }

    Ok(prepared)
}

/// Refuses an edit that reaches outside the workspace.
/// A language server is a subprocess, not a trusted peer:
/// without containment a rename could rewrite any file the
/// user can write (`~/.ssh`, another project) and closed
/// files would be saved silently. A target is allowed only
/// under the workspace root or when it is an open document
/// (the user explicitly opened that file). Paths compare
/// canonically, so a symlink inside the workspace pointing
/// out does not smuggle the edit past the check. A
/// versioned edit is also refused when the document has
/// synced at a different version since: its ranges describe
/// text that no longer exists.
fn ensure_contained(
    documents: &Documents,
    workspace_root: Option<&Path>,
    edit: &LspWorkspaceEdit,
    open_version: &dyn Fn(&Path) -> Option<i64>,
) -> Result<(), String> {
    let root_key = match workspace_root {
        Some(root) if !root.as_os_str().is_empty() => {
            let canonical = root.canonicalize().map_err(|_| {
                format!(
                    "workspace root {} is not accessible; edit refused",
                    root.display()
                )
            })?;
            if !canonical.is_dir() {
                return Err(format!(
                    "workspace root {} is not a folder; edit refused",
                    root.display()
                ));
            }
            Some(lsp::canonical_path_key(&canonical))
        }
        _ => None,
    };
    let open_keys: Vec<PathBuf> = documents
        .by_id
        .values()
        .filter(|open| open.image.is_none())
        .filter_map(|open| open.document.path())
        .map(lsp::canonical_path_key)
        .collect();
    for file in &edit.files {
        if file.edits.is_empty() {
            continue;
        }
        let path = Path::new(&file.path);
        let key = lsp::canonical_path_key(path);
        let contained =
            open_keys.contains(&key) || root_key.as_ref().is_some_and(|root| key.starts_with(root));
        if !contained {
            return Err(format!(
                "language server edit targets {}, outside the workspace \
                 and not an open document; refused",
                file.path
            ));
        }
        if let Some(expected) = file.expected_version {
            let current = open_version(path);
            if current != Some(expected) {
                return Err(current.map_or_else(
                    || {
                        format!(
                            "{} is not open at version {expected} the edit was \
                             computed against; refused, retry the action",
                            file.path
                        )
                    },
                    |current| {
                        format!(
                            "{} changed since the edit was computed \
                             (version {expected}, now {current}); refused, retry the action",
                            file.path
                        )
                    },
                ));
            }
        }
    }
    Ok(())
}

/// Applies a workspace edit across open and closed files.
///
/// Every file is prepared first: ranges validated against
/// current text (the in-memory text for open documents, the
/// disk text for closed ones), so a stale or hostile edit
/// changes nothing. Open documents then take the edit as
/// one journaled transaction each and stay dirty, like a
/// typed edit. Closed files are written to disk; one with
/// recovered unsaved edits is refused, because saving it
/// would silently persist edits the user never saved. If
/// applying fails partway, files already changed are rolled
/// back best-effort and the error says so. Targets outside
/// `workspace_root` that are not open documents are refused
/// before anything is prepared (see `ensure_contained`).
pub fn apply_workspace_edit(
    state: &EditorState,
    workspace_root: Option<&Path>,
    edit: &LspWorkspaceEdit,
) -> Result<ApplyOutcome, String> {
    lsp::validate_workspace_edit(edit)?;
    let mut documents = lock(state)?;
    ensure_contained(&documents, workspace_root, edit, &|path| {
        state.lsp.open_version(path)
    })?;
    let prepared = prepare_files(&mut documents, edit)?;
    let mut summary = LspApplySummary::default();
    let mut open_ids = Vec::new();
    let mut applied_open: Vec<u64> = Vec::new();
    let mut applied_closed: Vec<(PathBuf, Box<Document>)> = Vec::new();
    for file in prepared {
        let edits = file.edits();
        let outcome = match file {
            PreparedFile::Open {
                id, transaction, ..
            } => documents
                .get_mut(id)
                .and_then(|open| {
                    open.document
                        .apply_transaction(&transaction)
                        .map_err(|error| error.to_string())
                })
                .map(|()| {
                    applied_open.push(id);
                    open_ids.push(id);
                }),
            PreparedFile::Closed {
                path,
                mut document,
                transaction,
                ..
            } => document
                .apply_transaction(&transaction)
                .and_then(|()| document.save())
                .map_err(|error| format!("{}: {error}", path.display()))
                .map(|()| {
                    summary.saved_files += 1;
                    applied_closed.push((path, document));
                }),
        };
        if let Err(error) = outcome {
            let rolled_back = rollback(&mut documents, &applied_open, applied_closed);
            return Err(if rolled_back {
                format!("{error}; no files were changed")
            } else {
                format!("{error}; some files may already be changed")
            });
        }
        summary.files += 1;
        summary.edits += edits;
    }
    drop(documents);
    Ok(ApplyOutcome { summary, open_ids })
}

/// Undoes files an apply already changed: open documents
/// through their undo stack, closed files by undoing and
/// saving again. Returns whether everything was restored.
fn rollback(
    documents: &mut crate::state::Documents,
    applied_open: &[u64],
    applied_closed: Vec<(PathBuf, Box<Document>)>,
) -> bool {
    let mut restored = true;
    for id in applied_open {
        let undone = documents
            .get_mut(*id)
            .is_ok_and(|open| open.document.undo().is_ok_and(|done| done));
        restored &= undone;
    }
    for (_path, mut document) in applied_closed {
        restored &= document.undo().is_ok_and(|done| done) && document.save().is_ok();
    }
    restored
}

#[cfg(test)]
mod containment_tests {
    use super::*;
    use crate::lsp::{LspFileEdits, LspTextEdit};

    fn fixture(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("palim-lsp-apply-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("workspace")).unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::fs::write(root.join("workspace").join("a.py"), "old = 1\n").unwrap();
        std::fs::write(root.join("outside").join("b.py"), "old = 2\n").unwrap();
        root
    }

    fn edit_for(path: &Path, expected_version: Option<i64>) -> LspWorkspaceEdit {
        LspWorkspaceEdit {
            files: vec![LspFileEdits {
                path: path.display().to_string(),
                expected_version,
                edits: vec![LspTextEdit {
                    line: 0,
                    column: 0,
                    end_line: 0,
                    end_column: 3,
                    new_text: "new".to_owned(),
                }],
            }],
        }
    }

    #[test]
    fn outside_workspace_closed_file_is_refused_untouched() {
        let root = fixture("outside");
        let state = EditorState::default();
        let target = root.join("outside").join("b.py");
        let outcome = apply_workspace_edit(
            &state,
            Some(&root.join("workspace")),
            &edit_for(&target, None),
        );
        let error = outcome.err().expect("outside edit must be refused");
        assert!(error.contains("outside the workspace"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old = 2\n");
        /* No workspace root at all: same refusal, only open
         * documents may be edited. */
        assert!(apply_workspace_edit(&state, None, &edit_for(&target, None)).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old = 2\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn inside_workspace_closed_file_applies_and_saves() {
        let root = fixture("inside");
        let state = EditorState::default();
        let target = root.join("workspace").join("a.py");
        let outcome = apply_workspace_edit(
            &state,
            Some(&root.join("workspace")),
            &edit_for(&target, None),
        )
        .unwrap();
        assert_eq!(outcome.summary.saved_files, 1);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new = 1\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_document_outside_workspace_applies_dirty() {
        let root = fixture("open-outside");
        let state = EditorState::default();
        let target = root.join("outside").join("b.py");
        let id = {
            let mut documents = lock(&state).unwrap();
            documents.insert(Document::open(&target).unwrap(), None)
        };
        let outcome = apply_workspace_edit(
            &state,
            Some(&root.join("workspace")),
            &edit_for(&target, None),
        )
        .unwrap();
        assert_eq!(outcome.open_ids, vec![id]);
        assert_eq!(outcome.summary.saved_files, 0);
        /* Open edits stay dirty; disk is untouched. */
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old = 2\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escaping_workspace_is_refused() {
        let root = fixture("symlink");
        let link = root.join("workspace").join("link.py");
        std::os::unix::fs::symlink(root.join("outside").join("b.py"), &link).unwrap();
        let state = EditorState::default();
        let outcome = apply_workspace_edit(
            &state,
            Some(&root.join("workspace")),
            &edit_for(&link, None),
        );
        assert!(outcome
            .err()
            .expect("symlink escape must be refused")
            .contains("outside the workspace"));
        assert_eq!(
            std::fs::read_to_string(root.join("outside").join("b.py")).unwrap(),
            "old = 2\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_expected_version_is_refused_current_one_passes() {
        let root = fixture("version");
        let target = root.join("workspace").join("a.py");
        let documents = Documents::default();
        let workspace = root.join("workspace");
        let stale = ensure_contained(
            &documents,
            Some(&workspace),
            &edit_for(&target, Some(2)),
            &|_| Some(3),
        );
        assert!(stale
            .unwrap_err()
            .contains("changed since the edit was computed"));
        let unopened = ensure_contained(
            &documents,
            Some(&workspace),
            &edit_for(&target, Some(2)),
            &|_| None,
        );
        assert!(unopened.unwrap_err().contains("not open at version 2"));
        ensure_contained(
            &documents,
            Some(&workspace),
            &edit_for(&target, Some(3)),
            &|_| Some(3),
        )
        .unwrap();
        /* Unversioned edits carry no version claim to check. */
        ensure_contained(
            &documents,
            Some(&workspace),
            &edit_for(&target, None),
            &|_| None,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
