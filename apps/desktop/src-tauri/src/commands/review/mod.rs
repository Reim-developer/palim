//! Merge and agent-transaction review sessions.
//!
//! The core library computes merges and verifies agent
//! transactions; this module owns the sessions a user
//! reviews before anything is applied. A merge session
//! holds the outcome server-side: the frontend sees bounded
//! previews and sends one explicit resolution per conflict,
//! and applying goes through a verified whole-document
//! transaction guarded by the text the merge started from,
//! so a document edited in the meantime refuses instead of
//! being overwritten.
//!
//! An agent proposal is likewise validated against the
//! current document for preview, stored, and applied only
//! on explicit approval, revalidating at apply time. The
//! applied record carries the verified inverse, so rollback
//! is itself verified and refuses over newer edits.
//!
//! Every registry is bounded by count and by bytes, and
//! applying claims its session atomically: a second apply
//! of the same id finds nothing, never a rival copy.

pub(crate) mod agent;
pub(crate) mod merge;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use palim_core::{AppliedTransaction, MergeOutcome, VerifiedTransaction};
use serde::Serialize;
use tauri::State;

use crate::state::{ensure_text, lock, EditorState};

/// Largest input one merge session or proposal accepts.
/// The core allows more; the review surface bounds what
/// crosses IPC and what a person can meaningfully resolve.
pub(super) const MAX_REVIEW_BYTES: usize = 2 * 1024 * 1024;
/// Preview bytes per segment, conflict side, or edit side.
pub(super) const PREVIEW_BYTES: usize = 8 * 1024;
/// Total preview bytes one session or proposal DTO carries.
/// A per-segment cap alone amplifies: thousands of segments
/// at the per-segment cap is a hundred mebibytes of IPC.
pub(super) const PREVIEW_TOTAL_BYTES: usize = 256 * 1024;
/// Total preview bytes per entry in the review list.
pub(super) const LIST_PREVIEW_TOTAL_BYTES: usize = 64 * 1024;
/// Most sessions of each kind held at once, applied
/// records included: rollback history is bounded too, and
/// discarding one is an explicit action.
pub(super) const MAX_SESSIONS: usize = 32;
/// Most edits in one agent proposal.
pub(super) const MAX_PROPOSAL_EDITS: usize = 1_000;

/// Review sessions, keyed by stable id.
#[derive(Clone, Default)]
pub struct ReviewState {
    inner: Arc<Mutex<Registry>>,
}

#[derive(Default)]
pub(super) struct Registry {
    pub(super) merges: BTreeMap<u64, MergeSession>,
    pub(super) proposals: BTreeMap<u64, AgentProposal>,
    pub(super) applied: BTreeMap<u64, AppliedRecord>,
    pub(super) next_id: u64,
}

pub(super) struct MergeSession {
    pub(super) document_id: u64,
    pub(super) document_name: String,
    pub(super) base_name: String,
    pub(super) theirs_name: String,
    pub(super) ours_text: String,
    pub(super) outcome: MergeOutcome,
}

pub(super) struct AgentProposal {
    pub(super) document_id: u64,
    pub(super) document_name: String,
    pub(super) title: String,
    pub(super) transaction: VerifiedTransaction,
}

pub(super) struct AppliedRecord {
    pub(super) document_id: u64,
    pub(super) document_name: String,
    pub(super) title: String,
    pub(super) applied: AppliedTransaction,
}

pub(super) async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

impl ReviewState {
    pub(super) fn registry(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.inner
            .lock()
            .map_err(|_| "review state is unavailable".to_owned())
    }

    /// Claims a merge session for applying: removed
    /// atomically, so a concurrent apply of the same id
    /// finds nothing. A refused apply restores it.
    pub(super) fn take_merge(&self, id: u64) -> Result<MergeSession, String> {
        self.registry()?
            .merges
            .remove(&id)
            .ok_or_else(|| format!("merge session {id} does not exist"))
    }

    pub(super) fn restore_merge(&self, id: u64, session: MergeSession) {
        if let Ok(mut registry) = self.registry() {
            registry.merges.entry(id).or_insert(session);
        }
    }

    pub(super) fn take_proposal(&self, id: u64) -> Result<AgentProposal, String> {
        self.registry()?
            .proposals
            .remove(&id)
            .ok_or_else(|| format!("proposal {id} does not exist"))
    }

    pub(super) fn restore_proposal(&self, id: u64, proposal: AgentProposal) {
        if let Ok(mut registry) = self.registry() {
            registry.proposals.entry(id).or_insert(proposal);
        }
    }

    pub(super) fn take_applied(&self, id: u64) -> Result<AppliedRecord, String> {
        self.registry()?
            .applied
            .remove(&id)
            .ok_or_else(|| format!("applied record {id} does not exist"))
    }

    pub(super) fn restore_applied(&self, id: u64, record: AppliedRecord) {
        if let Ok(mut registry) = self.registry() {
            registry.applied.entry(id).or_insert(record);
        }
    }
}

/// A bounded preview drawn from a shared byte budget: the
/// per-item cap and the remaining total both apply, and
/// truncation is always reported.
pub(super) fn preview(text: &str, budget: &mut usize) -> (String, bool) {
    let cap = PREVIEW_BYTES.min(*budget);
    if text.len() <= cap {
        *budget -= text.len();
        return (text.to_owned(), false);
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    *budget -= end;
    (text[..end].to_owned(), true)
}

pub(super) fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

pub(super) fn document_text(
    editor: &EditorState,
    document_id: u64,
) -> Result<(String, String), String> {
    let mut documents = lock(editor)?;
    let open = documents.get_mut(document_id)?;
    ensure_text(open)?;
    if open.document.len() > MAX_REVIEW_BYTES {
        return Err(format!(
            "document exceeds {MAX_REVIEW_BYTES} bytes; merge review is bounded"
        ));
    }
    let name = open.name();
    let text = open
        .document
        .table()
        .text()
        .map_err(|error| error.to_string())?;
    drop(documents);
    Ok((name, text))
}

/// Everything the review panel lists.
#[derive(Serialize)]
pub struct ReviewListDto {
    pub merges: Vec<merge::MergeSessionDto>,
    pub proposals: Vec<agent::AgentProposalDto>,
    pub applied: Vec<agent::AgentAppliedDto>,
}

/// Lists merge sessions, proposals, and applied records.
/// List previews draw on a smaller total budget than a
/// single session view, so listing 32 sessions cannot
/// amplify into tens of mebibytes.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn review_list(
    state: State<'_, ReviewState>,
    editor: State<'_, EditorState>,
) -> Result<ReviewListDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || {
        let registry = state.registry()?;
        Ok(ReviewListDto {
            merges: registry
                .merges
                .iter()
                .map(|(id, session)| merge::session_dto(*id, session, LIST_PREVIEW_TOTAL_BYTES))
                .collect(),
            proposals: registry
                .proposals
                .iter()
                .map(|(id, proposal)| {
                    agent::proposal_dto(*id, proposal, &editor, LIST_PREVIEW_TOTAL_BYTES)
                })
                .collect(),
            applied: registry
                .applied
                .iter()
                .map(|(id, record)| agent::applied_dto(*id, record))
                .collect(),
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::agent::{
        apply_agent, propose_agent, rollback_agent, AgentEditDto, AgentProposalInput,
    };
    use super::merge::{apply_merge, start_merge, MergeUnitDto, ResolutionDto};
    use super::{preview, ReviewState, PREVIEW_BYTES};
    use crate::state::{lock, EditorState};
    use palim_core::Document;

    fn editor_with(text: &str) -> (EditorState, u64) {
        let editor = EditorState::default();
        let mut document = Document::untitled();
        document.insert(0, text).unwrap();
        let id = lock(&editor)
            .unwrap()
            .insert(document, Some("Untitled".to_owned()));
        (editor, id)
    }

    fn document_text(editor: &EditorState, id: u64) -> String {
        let mut documents = lock(editor).unwrap();
        let open = documents.get_mut(id).unwrap();
        let text = open.document.table().text().unwrap();
        drop(documents);
        text
    }

    fn scratch_file(tag: &str, text: &str) -> String {
        let path =
            std::env::temp_dir().join(format!("palim-review-{tag}-{}.txt", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path.display().to_string()
    }

    #[test]
    fn merge_review_resolves_and_applies() {
        let (editor, id) = editor_with("one\nours\nthree\n");
        let base = scratch_file("base", "one\ntwo\nthree\n");
        let theirs = scratch_file("theirs", "one\ntheirs\nthree\n");
        let state = ReviewState::default();
        let session = start_merge(&state, &editor, id, &base, &theirs, MergeUnitDto::Line).unwrap();
        assert_eq!(session.conflicts, 1);
        let applied = apply_merge(&state, &editor, session.id, &[ResolutionDto::Theirs]).unwrap();
        assert!(applied.changed);
        assert_eq!(document_text(&editor, id), "one\ntheirs\nthree\n");
        /* The session is consumed by a successful apply. */
        assert!(apply_merge(&state, &editor, session.id, &[]).is_err());
    }

    #[test]
    fn merge_apply_refuses_when_the_document_moved_on() {
        let (editor, id) = editor_with("one\nours\n");
        let base = scratch_file("base2", "one\ntwo\n");
        let theirs = scratch_file("theirs2", "one\ntheirs\n");
        let state = ReviewState::default();
        let session = start_merge(&state, &editor, id, &base, &theirs, MergeUnitDto::Line).unwrap();
        {
            let mut documents = lock(&editor).unwrap();
            documents
                .get_mut(id)
                .unwrap()
                .document
                .insert(0, "edited ")
                .unwrap();
        }
        let refused = apply_merge(&state, &editor, session.id, &[ResolutionDto::Theirs]);
        assert!(refused.is_err());
        assert_eq!(document_text(&editor, id), "edited one\nours\n");
    }

    #[test]
    fn agent_proposal_applies_and_rolls_back() {
        let (editor, id) = editor_with("hello world");
        let state = ReviewState::default();
        let proposal = propose_agent(
            &state,
            &editor,
            AgentProposalInput {
                document_id: id,
                title: "Rename".to_owned(),
                precondition: None,
                edits: vec![AgentEditDto {
                    start: 6,
                    end: 11,
                    expected: "world".to_owned(),
                    replacement: "palim".to_owned(),
                }],
            },
        )
        .unwrap();
        assert!(proposal.valid, "{:?}", proposal.failures);
        let applied = apply_agent(&state, &editor, proposal.id).unwrap();
        assert_eq!(document_text(&editor, id), "hello palim");
        let rolled = rollback_agent(&state, &editor, applied.applied.id).unwrap();
        assert_eq!(document_text(&editor, id), "hello world");
        /* The rollback record re-applies the change. */
        rollback_agent(&state, &editor, rolled.applied.id).unwrap();
        assert_eq!(document_text(&editor, id), "hello palim");
    }

    #[test]
    fn agent_proposal_that_does_not_verify_applies_nothing() {
        let (editor, id) = editor_with("hello world");
        let state = ReviewState::default();
        let proposal = propose_agent(
            &state,
            &editor,
            AgentProposalInput {
                document_id: id,
                title: "Stale".to_owned(),
                precondition: None,
                edits: vec![AgentEditDto {
                    start: 6,
                    end: 11,
                    expected: "mars".to_owned(),
                    replacement: "palim".to_owned(),
                }],
            },
        )
        .unwrap();
        assert!(!proposal.valid);
        assert!(apply_agent(&state, &editor, proposal.id).is_err());
        assert_eq!(document_text(&editor, id), "hello world");
    }

    #[test]
    fn previews_truncate_on_a_boundary_and_say_so() {
        let text = "é".repeat(PREVIEW_BYTES);
        let mut budget = usize::MAX;
        let (shown, truncated) = preview(&text, &mut budget);
        assert!(truncated);
        assert!(shown.len() <= PREVIEW_BYTES);
        assert!(shown.chars().all(|c| c == 'é'));
        assert_eq!(preview("short", &mut budget), ("short".to_owned(), false));
    }
    #[test]
    fn oversized_proposal_is_refused_before_storing() {
        let (editor, id) = editor_with("hello");
        let state = ReviewState::default();
        let proposal = propose_agent(
            &state,
            &editor,
            AgentProposalInput {
                document_id: id,
                title: "Huge".to_owned(),
                precondition: None,
                edits: vec![AgentEditDto {
                    start: 0,
                    end: 0,
                    expected: String::new(),
                    replacement: "x".repeat(super::MAX_REVIEW_BYTES + 1),
                }],
            },
        );
        assert!(proposal.is_err());
        assert!(state.registry().unwrap().proposals.is_empty());
    }

    #[test]
    fn double_apply_applies_once() {
        let (editor, id) = editor_with("hello world");
        let state = ReviewState::default();
        let proposal = propose_agent(
            &state,
            &editor,
            AgentProposalInput {
                document_id: id,
                title: "Rename".to_owned(),
                precondition: None,
                edits: vec![AgentEditDto {
                    start: 6,
                    end: 11,
                    expected: "world".to_owned(),
                    replacement: "palim".to_owned(),
                }],
            },
        )
        .unwrap();
        apply_agent(&state, &editor, proposal.id).unwrap();
        assert!(apply_agent(&state, &editor, proposal.id).is_err());
        assert_eq!(document_text(&editor, id), "hello palim");
        assert_eq!(state.registry().unwrap().applied.len(), 1);
    }

    #[test]
    fn preview_budget_bounds_the_total() {
        let text = "x".repeat(PREVIEW_BYTES);
        let mut budget = PREVIEW_BYTES;
        let (first, first_truncated) = preview(&text, &mut budget);
        assert_eq!(first.len(), PREVIEW_BYTES);
        assert!(!first_truncated);
        let (second, second_truncated) = preview(&text, &mut budget);
        assert!(second.is_empty());
        assert!(second_truncated);
    }
}
