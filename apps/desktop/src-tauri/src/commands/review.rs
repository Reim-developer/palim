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

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, Mutex};

use palim_core::{
    merge3, AppliedTransaction, ContentHash, MergeOptions, MergeOutcome, MergeSegment, MergeUnit,
    Resolution, VerifiedEdit, VerifiedTransaction,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::{ensure_text, lock, stats, EditorState, Stats};

/// Largest input one merge session accepts, per side. The
/// core merge allows more; the review surface bounds what
/// crosses IPC and what a person can meaningfully resolve.
const MAX_REVIEW_BYTES: usize = 2 * 1024 * 1024;
/// Preview bytes per segment or conflict side.
const PREVIEW_BYTES: usize = 64 * 1024;
/// Most sessions of each kind held at once.
const MAX_SESSIONS: usize = 32;
/// Most edits in one agent proposal.
const MAX_PROPOSAL_EDITS: usize = 1_000;

/// Review sessions, keyed by stable id.
#[derive(Clone, Default)]
pub struct ReviewState {
    inner: Arc<Mutex<Registry>>,
}

#[derive(Default)]
struct Registry {
    merges: BTreeMap<u64, MergeSession>,
    proposals: BTreeMap<u64, AgentProposal>,
    applied: BTreeMap<u64, AppliedRecord>,
    next_id: u64,
}

struct MergeSession {
    document_id: u64,
    document_name: String,
    base_name: String,
    theirs_name: String,
    ours_text: String,
    outcome: MergeOutcome,
}

struct AgentProposal {
    document_id: u64,
    document_name: String,
    title: String,
    transaction: VerifiedTransaction,
}

struct AppliedRecord {
    document_id: u64,
    document_name: String,
    title: String,
    applied: AppliedTransaction,
}

async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

impl ReviewState {
    fn registry(&self) -> Result<std::sync::MutexGuard<'_, Registry>, String> {
        self.inner
            .lock()
            .map_err(|_| "review state is unavailable".to_owned())
    }
}

/// One merge segment for display. Text is a bounded preview;
/// `truncated` says the preview is partial. Resolution
/// choices still apply the exact server-side text.
#[derive(Serialize)]
pub struct MergeSegmentDto {
    /// `stable` or `conflict`.
    pub kind: &'static str,
    /// Stable text preview, for stable segments.
    pub text: Option<String>,
    /// Base side preview, for conflicts.
    pub base: Option<String>,
    /// Ours side preview, for conflicts.
    pub ours: Option<String>,
    /// Theirs side preview, for conflicts.
    pub theirs: Option<String>,
    /// Whether any preview here was truncated.
    pub truncated: bool,
}

/// A merge session as the panel renders it.
#[derive(Serialize)]
pub struct MergeSessionDto {
    pub id: u64,
    pub document_id: u64,
    pub document_name: String,
    pub base_name: String,
    pub theirs_name: String,
    pub conflict_count: usize,
    pub segments: Vec<MergeSegmentDto>,
}

/// One explicit conflict resolution from the panel.
#[derive(Deserialize)]
pub struct ResolutionDto {
    /// `ours`, `theirs`, `base`, or `custom`.
    pub kind: String,
    /// Replacement text for `custom`.
    #[serde(default)]
    pub custom: Option<String>,
}

/// What applying a merge did.
#[derive(Serialize)]
pub struct MergeApplyDto {
    pub stats: Stats,
    /// Whether the document text changed. A merge resolving
    /// to the current text changes nothing and says so.
    pub changed: bool,
}

fn preview(text: &str) -> (String, bool) {
    if text.len() <= PREVIEW_BYTES {
        return (text.to_owned(), false);
    }
    let mut end = PREVIEW_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), true)
}

fn segment_dto(segment: &MergeSegment) -> MergeSegmentDto {
    match segment {
        MergeSegment::Stable { text, .. } => {
            let (text, truncated) = preview(text);
            MergeSegmentDto {
                kind: "stable",
                text: Some(text),
                base: None,
                ours: None,
                theirs: None,
                truncated,
            }
        }
        MergeSegment::Conflict(conflict) => {
            let (base, base_truncated) = preview(&conflict.base);
            let (ours, ours_truncated) = preview(&conflict.ours);
            let (theirs, theirs_truncated) = preview(&conflict.theirs);
            MergeSegmentDto {
                kind: "conflict",
                text: None,
                base: Some(base),
                ours: Some(ours),
                theirs: Some(theirs),
                truncated: base_truncated || ours_truncated || theirs_truncated,
            }
        }
    }
}

fn session_dto(id: u64, session: &MergeSession) -> MergeSessionDto {
    MergeSessionDto {
        id,
        document_id: session.document_id,
        document_name: session.document_name.clone(),
        base_name: session.base_name.clone(),
        theirs_name: session.theirs_name.clone(),
        conflict_count: session.outcome.conflict_count(),
        segments: session.outcome.segments().iter().map(segment_dto).collect(),
    }
}

fn read_capped_text(path: &str) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(MAX_REVIEW_BYTES).unwrap_or(u64::MAX) + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {path}: {error}"))?;
    if bytes.len() > MAX_REVIEW_BYTES {
        return Err(format!(
            "{path} exceeds {MAX_REVIEW_BYTES} bytes; merge review is bounded"
        ));
    }
    String::from_utf8(bytes).map_err(|_| format!("{path} is not valid UTF-8 text"))
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map_or_else(
        || path.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn document_text(editor: &EditorState, document_id: u64) -> Result<(String, String), String> {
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
    Ok((name, text))
}

/// Starts a merge review: the open document is `ours`, and
/// `base_path` / `theirs_path` are read as text files.
/// Nothing is applied.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn merge_start(
    state: State<'_, ReviewState>,
    editor: State<'_, EditorState>,
    document_id: u64,
    base_path: String,
    theirs_path: String,
    unit: String,
) -> Result<MergeSessionDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || {
        let unit = match unit.as_str() {
            "line" => MergeUnit::Line,
            "block" => MergeUnit::Block,
            other => return Err(format!("unknown merge unit {other:?}")),
        };
        let (document_name, ours_text) = document_text(&editor, document_id)?;
        let base_text = read_capped_text(&base_path)?;
        let theirs_text = read_capped_text(&theirs_path)?;
        let outcome = merge3(
            &base_text,
            &ours_text,
            &theirs_text,
            MergeOptions {
                unit,
                max_input_bytes: MAX_REVIEW_BYTES,
                ..MergeOptions::default()
            },
        )
        .map_err(|error| error.to_string())?;
        let mut registry = state.registry()?;
        if registry.merges.len() >= MAX_SESSIONS {
            return Err("too many merge sessions; discard one first".to_owned());
        }
        registry.next_id += 1;
        let id = registry.next_id;
        let session = MergeSession {
            document_id,
            document_name,
            base_name: file_name(&base_path),
            theirs_name: file_name(&theirs_path),
            ours_text,
            outcome,
        };
        let dto = session_dto(id, &session);
        registry.merges.insert(id, session);
        Ok(dto)
    })
    .await
}

/// Applies a merge session with one resolution per conflict.
/// The document must still hold the text the merge started
/// from; otherwise nothing is applied.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn merge_apply(
    state: State<'_, ReviewState>,
    editor: State<'_, EditorState>,
    session_id: u64,
    resolutions: Vec<ResolutionDto>,
) -> Result<MergeApplyDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || {
        let resolutions = resolutions
            .iter()
            .map(|resolution| match resolution.kind.as_str() {
                "ours" => Ok(Resolution::Ours),
                "theirs" => Ok(Resolution::Theirs),
                "base" => Ok(Resolution::Base),
                "custom" => Ok(Resolution::Custom(
                    resolution.custom.clone().unwrap_or_default(),
                )),
                other => Err(format!("unknown resolution {other:?}")),
            })
            .collect::<Result<Vec<_>, String>>()?;
        /* The session is removed only after a successful
         * apply: a refused apply (the document moved on)
         * leaves it stored so the user can review again
         * instead of losing the resolutions. */
        let session = {
            let registry = state.registry()?;
            let stored = registry
                .merges
                .get(&session_id)
                .ok_or_else(|| format!("merge session {session_id} does not exist"))?;
            MergeSession {
                document_id: stored.document_id,
                document_name: stored.document_name.clone(),
                base_name: stored.base_name.clone(),
                theirs_name: stored.theirs_name.clone(),
                ours_text: stored.ours_text.clone(),
                outcome: stored.outcome.clone(),
            }
        };
        let resolved = session
            .outcome
            .resolve(&resolutions)
            .map_err(|error| error.to_string())?;
        let changed = resolved != session.ours_text;
        let mut documents = lock(&editor)?;
        let open = documents.get_mut(session.document_id)?;
        ensure_text(open)?;
        if changed {
            let transaction =
                VerifiedTransaction::whole_document(&session.ours_text, resolved);
            open.document
                .apply_verified(&transaction)
                .map_err(|error| {
                    format!(
                        "the document changed since the merge started; nothing was applied ({error})"
                    )
                })?;
        } else if open.document.table().text().map_err(|e| e.to_string())? != session.ours_text {
            return Err(
                "the document changed since the merge started; nothing was applied".to_owned(),
            );
        }
        let document_stats = stats(session.document_id, open);
        drop(documents);
        state.registry()?.merges.remove(&session_id);
        Ok(MergeApplyDto {
            stats: document_stats,
            changed,
        })
    })
    .await
}

/// Discards a merge session without applying it.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn merge_discard(state: State<'_, ReviewState>, session_id: u64) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        state
            .registry()?
            .merges
            .remove(&session_id)
            .map(|_| ())
            .ok_or_else(|| format!("merge session {session_id} does not exist"))
    })
    .await
}

/// One proposed edit from an agent, in byte coordinates of
/// the document as the agent read it.
#[derive(Deserialize)]
pub struct AgentEditDto {
    pub start: usize,
    pub end: usize,
    pub expected: String,
    pub replacement: String,
}

/// An agent proposal as submitted for review.
#[derive(Deserialize)]
pub struct AgentProposalInput {
    pub document_id: u64,
    pub title: String,
    /// Whole-document hash precondition, hex, when the agent
    /// read the whole document.
    #[serde(default)]
    pub precondition: Option<String>,
    pub edits: Vec<AgentEditDto>,
}

/// One edit as the panel previews it.
#[derive(Serialize)]
pub struct AgentEditPreview {
    pub start: usize,
    pub end: usize,
    pub expected: String,
    pub replacement: String,
    pub truncated: bool,
}

/// A stored proposal with its validation outcome.
#[derive(Serialize)]
pub struct AgentProposalDto {
    pub id: u64,
    pub document_id: u64,
    pub document_name: String,
    pub title: String,
    /// Whether every edit verifies against the document as
    /// it stands now. Approval revalidates regardless.
    pub valid: bool,
    /// Validation failures, one line each.
    pub failures: Vec<String>,
    pub edits: Vec<AgentEditPreview>,
}

/// An applied proposal that can still be rolled back.
#[derive(Serialize)]
pub struct AgentAppliedDto {
    pub id: u64,
    pub document_id: u64,
    pub document_name: String,
    pub title: String,
    pub edit_count: usize,
}

/// What applying or rolling back did.
#[derive(Serialize)]
pub struct AgentApplyDto {
    pub stats: Stats,
    /// The applied record now available for rollback (the
    /// inverse after a rollback, so it can be re-applied).
    pub applied: AgentAppliedDto,
}

/// Everything the review panel lists.
#[derive(Serialize)]
pub struct ReviewListDto {
    pub merges: Vec<MergeSessionDto>,
    pub proposals: Vec<AgentProposalDto>,
    pub applied: Vec<AgentAppliedDto>,
}

fn proposal_dto(id: u64, proposal: &AgentProposal, editor: &EditorState) -> AgentProposalDto {
    let failures = {
        let documents = lock(editor);
        match documents {
            Ok(mut documents) => match documents.get_mut(proposal.document_id) {
                Ok(open) => match proposal.transaction.validate(open.document.table()) {
                    Ok(()) => Vec::new(),
                    Err(error) => vec![error.to_string()],
                },
                Err(error) => vec![error],
            },
            Err(error) => vec![error],
        }
    };
    AgentProposalDto {
        id,
        document_id: proposal.document_id,
        document_name: proposal.document_name.clone(),
        title: proposal.title.clone(),
        valid: failures.is_empty(),
        failures,
        edits: proposal
            .transaction
            .edits
            .iter()
            .map(|edit| {
                let (expected, expected_truncated) = preview(&edit.expected);
                let (replacement, replacement_truncated) = preview(&edit.replacement);
                AgentEditPreview {
                    start: edit.range.start,
                    end: edit.range.end,
                    expected,
                    replacement,
                    truncated: expected_truncated || replacement_truncated,
                }
            })
            .collect(),
    }
}

fn applied_dto(id: u64, record: &AppliedRecord) -> AgentAppliedDto {
    AgentAppliedDto {
        id,
        document_id: record.document_id,
        document_name: record.document_name.clone(),
        title: record.title.clone(),
        edit_count: record.applied.edit_count(),
    }
}

/// Stores an agent proposal for review and reports whether
/// it verifies against the document as it stands. Nothing
/// is applied.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn agent_propose(
    state: State<'_, ReviewState>,
    editor: State<'_, EditorState>,
    proposal: AgentProposalInput,
) -> Result<AgentProposalDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || {
        if proposal.edits.is_empty() || proposal.edits.len() > MAX_PROPOSAL_EDITS {
            return Err(format!("a proposal carries 1-{MAX_PROPOSAL_EDITS} edits"));
        }
        let title = proposal.title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 200 {
            return Err("a proposal title is 1-200 characters".to_owned());
        }
        let mut transaction = VerifiedTransaction::new(
            proposal
                .edits
                .into_iter()
                .map(|edit| VerifiedEdit {
                    range: edit.start..edit.end,
                    expected: edit.expected,
                    replacement: edit.replacement,
                })
                .collect(),
        );
        if let Some(precondition) = &proposal.precondition {
            let hash = ContentHash::from_hex(precondition).map_err(|error| error.to_string())?;
            transaction = transaction.with_precondition(hash);
        }
        let document_name = {
            let mut documents = lock(&editor)?;
            let open = documents.get_mut(proposal.document_id)?;
            ensure_text(open)?;
            open.name()
        };
        let stored = AgentProposal {
            document_id: proposal.document_id,
            document_name,
            title,
            transaction,
        };
        let mut registry = state.registry()?;
        if registry.proposals.len() >= MAX_SESSIONS {
            return Err("too many proposals; discard one first".to_owned());
        }
        registry.next_id += 1;
        let id = registry.next_id;
        let dto = proposal_dto(id, &stored, &editor);
        registry.proposals.insert(id, stored);
        Ok(dto)
    })
    .await
}

/// Approves and applies a proposal, revalidating against
/// the document as it stands. A proposal that no longer
/// verifies applies nothing and stays stored for review.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn agent_apply(
    state: State<'_, ReviewState>,
    editor: State<'_, EditorState>,
    proposal_id: u64,
) -> Result<AgentApplyDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || {
        let proposal = {
            let registry = state.registry()?;
            let stored = registry
                .proposals
                .get(&proposal_id)
                .ok_or_else(|| format!("proposal {proposal_id} does not exist"))?;
            AgentProposal {
                document_id: stored.document_id,
                document_name: stored.document_name.clone(),
                title: stored.title.clone(),
                transaction: stored.transaction.clone(),
            }
        };
        let (applied, document_stats) = {
            let mut documents = lock(&editor)?;
            let open = documents.get_mut(proposal.document_id)?;
            ensure_text(open)?;
            let applied = open
                .document
                .apply_verified(&proposal.transaction)
                .map_err(|error| error.to_string())?;
            (applied, stats(proposal.document_id, open))
        };
        let mut registry = state.registry()?;
        registry.proposals.remove(&proposal_id);
        registry.next_id += 1;
        let id = registry.next_id;
        let record = AppliedRecord {
            document_id: proposal.document_id,
            document_name: proposal.document_name,
            title: proposal.title,
            applied,
        };
        let dto = applied_dto(id, &record);
        registry.applied.insert(id, record);
        Ok(AgentApplyDto {
            stats: document_stats,
            applied: dto,
        })
    })
    .await
}

/// Discards a proposal without applying it.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn agent_discard(state: State<'_, ReviewState>, proposal_id: u64) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        state
            .registry()?
            .proposals
            .remove(&proposal_id)
            .map(|_| ())
            .ok_or_else(|| format!("proposal {proposal_id} does not exist"))
    })
    .await
}

/// Rolls back an applied proposal through its verified
/// inverse. Refuses, changing nothing, when the document
/// has moved on since the proposal applied. The rollback
/// itself becomes the applied record, so it can be
/// re-applied the same way.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn agent_rollback(
    state: State<'_, ReviewState>,
    editor: State<'_, EditorState>,
    applied_id: u64,
) -> Result<AgentApplyDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || {
        let (document_id, document_name, title, applied) = {
            let registry = state.registry()?;
            let record = registry
                .applied
                .get(&applied_id)
                .ok_or_else(|| format!("applied record {applied_id} does not exist"))?;
            (
                record.document_id,
                record.document_name.clone(),
                record.title.clone(),
                record.applied.clone(),
            )
        };
        let (rolled_back, document_stats) = {
            let mut documents = lock(&editor)?;
            let open = documents.get_mut(document_id)?;
            ensure_text(open)?;
            let rolled_back = open
                .document
                .rollback_verified(&applied)
                .map_err(|error| error.to_string())?;
            (rolled_back, stats(document_id, open))
        };
        let mut registry = state.registry()?;
        registry.applied.remove(&applied_id);
        registry.next_id += 1;
        let id = registry.next_id;
        let record = AppliedRecord {
            document_id,
            document_name,
            title,
            applied: rolled_back,
        };
        let dto = applied_dto(id, &record);
        registry.applied.insert(id, record);
        Ok(AgentApplyDto {
            stats: document_stats,
            applied: dto,
        })
    })
    .await
}

/// Lists merge sessions, proposals, and applied records.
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
                .map(|(id, session)| session_dto(*id, session))
                .collect(),
            proposals: registry
                .proposals
                .iter()
                .map(|(id, proposal)| proposal_dto(*id, proposal, &editor))
                .collect(),
            applied: registry
                .applied
                .iter()
                .map(|(id, record)| applied_dto(*id, record))
                .collect(),
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{preview, PREVIEW_BYTES};

    #[test]
    fn previews_truncate_on_a_boundary_and_say_so() {
        let text = "é".repeat(PREVIEW_BYTES);
        let (shown, truncated) = preview(&text);
        assert!(truncated);
        assert!(shown.len() <= PREVIEW_BYTES);
        assert!(shown.chars().all(|c| c == 'é'));
        assert_eq!(preview("short"), ("short".to_owned(), false));
    }
}
