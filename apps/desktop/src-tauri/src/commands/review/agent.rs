//! Agent-transaction review: propose, apply, roll back,
//! discard. Nothing applies without explicit approval, and
//! approval revalidates against the document as it stands.

use std::collections::BTreeMap;
use std::sync::Arc;

use palim_core::{ContentHash, PieceTable, VerifiedEdit, VerifiedTransaction};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{
    blocking, preview, AgentProposal, AppliedRecord, ReviewState, MAX_PROPOSAL_EDITS,
    MAX_REVIEW_BYTES, MAX_SESSIONS, PREVIEW_TOTAL_BYTES,
};
use crate::state::{ensure_text, lock, stats, EditorState, Stats};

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
    pub expected_truncated: bool,
    pub replacement: String,
    pub replacement_truncated: bool,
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

/// A proposal DTO from its already-computed validation
/// failures. Pure preview building: no locks, no hashing.
pub(super) fn proposal_dto(
    id: u64,
    proposal: &AgentProposal,
    failures: Vec<String>,
    total: usize,
) -> AgentProposalDto {
    AgentProposalDto {
        id,
        document_id: proposal.document_id,
        document_name: proposal.document_name.clone(),
        title: proposal.title.clone(),
        valid: failures.is_empty(),
        failures,
        edits: {
            let mut budget = total;
            proposal
                .transaction
                .edits
                .iter()
                .map(|edit| {
                    let (expected, expected_truncated) = preview(&edit.expected, &mut budget);
                    let (replacement, replacement_truncated) =
                        preview(&edit.replacement, &mut budget);
                    AgentEditPreview {
                        start: edit.range.start,
                        end: edit.range.end,
                        expected,
                        expected_truncated,
                        replacement,
                        replacement_truncated,
                    }
                })
                .collect()
        },
    }
}

/// A snapshot of one document's table, taken under the
/// editor lock and validated after it is released: hashing
/// a whole document for a precondition must not block
/// editing behind the editor lock.
fn document_snapshot(editor: &EditorState, document_id: u64) -> Result<PieceTable, String> {
    let mut documents = lock(editor)?;
    let open = documents.get_mut(document_id)?;
    let snapshot = open.document.table().snapshot();
    drop(documents);
    Ok(snapshot)
}

fn failures_of(result: Result<(), palim_core::TransactionError>) -> Vec<String> {
    match result {
        Ok(()) => Vec::new(),
        Err(error) => vec![error.to_string()],
    }
}

/// Validation failures for one proposal, against a snapshot
/// of its document as it stands now.
pub(super) fn proposal_failures(proposal: &AgentProposal, editor: &EditorState) -> Vec<String> {
    match document_snapshot(editor, proposal.document_id) {
        Ok(table) => failures_of(proposal.transaction.validate(&table)),
        Err(error) => vec![error],
    }
}

/// DTOs for a list of proposals, revalidating each against
/// its document as it stands. Proposals naming the same
/// document share one table snapshot, and a document with
/// preconditioned proposals is hashed once for all of them,
/// not once per proposal. No registry or editor lock is
/// held while validating or hashing.
pub(super) fn proposals_dto(
    proposals: &[(u64, Arc<AgentProposal>)],
    editor: &EditorState,
    total: usize,
) -> Vec<AgentProposalDto> {
    let mut snapshots: BTreeMap<u64, Result<PieceTable, String>> = BTreeMap::new();
    let mut hashes: BTreeMap<u64, ContentHash> = BTreeMap::new();
    proposals
        .iter()
        .map(|(id, proposal)| {
            let snapshot = snapshots
                .entry(proposal.document_id)
                .or_insert_with(|| document_snapshot(editor, proposal.document_id));
            let failures = match snapshot {
                Err(error) => vec![error.clone()],
                Ok(table) => {
                    if proposal.transaction.precondition.is_some() {
                        let hash = *hashes
                            .entry(proposal.document_id)
                            .or_insert_with(|| ContentHash::of_table(table));
                        failures_of(
                            proposal
                                .transaction
                                .validate_with_document_hash(table, hash),
                        )
                    } else {
                        failures_of(proposal.transaction.validate(table))
                    }
                }
            };
            proposal_dto(*id, proposal, failures, total)
        })
        .collect()
}

pub(super) fn applied_dto(id: u64, record: &AppliedRecord) -> AgentAppliedDto {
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
    blocking(move || propose_agent(&state, &editor, proposal)).await
}
pub(super) fn propose_agent(
    state: &ReviewState,
    editor: &EditorState,
    proposal: AgentProposalInput,
) -> Result<AgentProposalDto, String> {
    if proposal.edits.is_empty() || proposal.edits.len() > MAX_PROPOSAL_EDITS {
        return Err(format!("a proposal carries 1-{MAX_PROPOSAL_EDITS} edits"));
    }
    /* The title is stored as written; a whitespace-only
     * or oversized title is refused, never trimmed into a
     * different one. */
    let title = proposal.title;
    if title.trim().is_empty() || title.chars().count() > 200 {
        return Err("a proposal title is 1-200 characters".to_owned());
    }
    /* Proposal text is bounded in total, not only by edit
     * count: a thousand edits can carry gigabytes. */
    let proposal_bytes: usize = proposal
        .edits
        .iter()
        .map(|edit| edit.expected.len() + edit.replacement.len())
        .sum();
    if proposal_bytes > MAX_REVIEW_BYTES {
        return Err(format!(
            "a proposal carries at most {MAX_REVIEW_BYTES} bytes of edit text"
        ));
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
        let mut documents = lock(editor)?;
        let open = documents.get_mut(proposal.document_id)?;
        ensure_text(open)?;
        let name = open.name();
        drop(documents);
        name
    };
    let stored = Arc::new(AgentProposal {
        document_id: proposal.document_id,
        document_name,
        title,
        transaction,
    });
    let id = {
        let mut registry = state.registry()?;
        if registry.proposals.len() >= MAX_SESSIONS {
            return Err("too many proposals; discard one first".to_owned());
        }
        registry.next_id += 1;
        let id = registry.next_id;
        registry.proposals.insert(id, Arc::clone(&stored));
        drop(registry);
        id
    };
    /* Validated after the registry lock is released, against
     * a document snapshot: revalidation hashes the document
     * and must not block other review actions behind it. */
    Ok(proposal_dto(
        id,
        &stored,
        proposal_failures(&stored, editor),
        PREVIEW_TOTAL_BYTES,
    ))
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
    blocking(move || apply_agent(&state, &editor, proposal_id)).await
}
pub(super) fn apply_agent(
    state: &ReviewState,
    editor: &EditorState,
    proposal_id: u64,
) -> Result<AgentApplyDto, String> {
    /* Rollback history is bounded: applying into a full
     * applied registry refuses before anything changes,
     * naming the remedy. */
    if state.registry()?.applied.len() >= MAX_SESSIONS {
        return Err("too many applied proposals kept for rollback; discard one first".to_owned());
    }
    /* Claimed atomically; a refused apply restores the
     * proposal for review. */
    let proposal = state.take_proposal(proposal_id)?;
    let result = apply_claimed(state, editor, proposal_id, &proposal);
    if result.is_err() {
        state.restore_proposal(proposal_id, proposal);
    }
    result
}

fn apply_claimed(
    state: &ReviewState,
    editor: &EditorState,
    _proposal_id: u64,
    proposal: &AgentProposal,
) -> Result<AgentApplyDto, String> {
    let (applied, document_stats) = {
        let mut documents = lock(editor)?;
        let open = documents.get_mut(proposal.document_id)?;
        ensure_text(open)?;
        let applied = open
            .document
            .apply_verified(&proposal.transaction)
            .map_err(|error| error.to_string())?;
        let document_stats = stats(proposal.document_id, open);
        drop(documents);
        (applied, document_stats)
    };
    let record = Arc::new(AppliedRecord {
        document_id: proposal.document_id,
        document_name: proposal.document_name.clone(),
        title: proposal.title.clone(),
        applied,
    });
    let id = {
        let mut registry = state.registry()?;
        registry.next_id += 1;
        let id = registry.next_id;
        registry.applied.insert(id, Arc::clone(&record));
        drop(registry);
        id
    };
    let dto = applied_dto(id, &record);
    Ok(AgentApplyDto {
        stats: document_stats,
        applied: dto,
    })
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
    blocking(move || rollback_agent(&state, &editor, applied_id)).await
}
pub(super) fn rollback_agent(
    state: &ReviewState,
    editor: &EditorState,
    applied_id: u64,
) -> Result<AgentApplyDto, String> {
    let record = state.take_applied(applied_id)?;
    let result = rollback_claimed(state, editor, &record);
    if result.is_err() {
        state.restore_applied(applied_id, record);
    }
    result
}

fn rollback_claimed(
    state: &ReviewState,
    editor: &EditorState,
    record: &AppliedRecord,
) -> Result<AgentApplyDto, String> {
    let (rolled_back, document_stats) = {
        let mut documents = lock(editor)?;
        let open = documents.get_mut(record.document_id)?;
        ensure_text(open)?;
        let rolled_back = open
            .document
            .rollback_verified(&record.applied)
            .map_err(|error| error.to_string())?;
        let document_stats = stats(record.document_id, open);
        drop(documents);
        (rolled_back, document_stats)
    };
    let record = Arc::new(AppliedRecord {
        document_id: record.document_id,
        document_name: record.document_name.clone(),
        title: record.title.clone(),
        applied: rolled_back,
    });
    let id = {
        let mut registry = state.registry()?;
        registry.next_id += 1;
        let id = registry.next_id;
        registry.applied.insert(id, Arc::clone(&record));
        drop(registry);
        id
    };
    let dto = applied_dto(id, &record);
    Ok(AgentApplyDto {
        stats: document_stats,
        applied: dto,
    })
}

/// Discards an applied record, giving up its rollback.
/// Explicit, so bounded rollback history never silently
/// evicts a record the user still wants.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // Tauri injects State by value.
pub async fn agent_discard_applied(
    state: State<'_, ReviewState>,
    applied_id: u64,
) -> Result<(), String> {
    let state = state.inner().clone();
    blocking(move || {
        state
            .registry()?
            .applied
            .remove(&applied_id)
            .map(|_| ())
            .ok_or_else(|| format!("applied record {applied_id} does not exist"))
    })
    .await
}
