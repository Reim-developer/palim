//! Merge review sessions: start, resolve, apply, discard.

use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use palim_core::{merge3, MergeOptions, MergeSegment, MergeUnit, Resolution, VerifiedTransaction};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{
    blocking, document_text, preview, MergeSession, ReviewState, MAX_PREVIEW_SEGMENTS,
    MAX_REVIEW_BYTES, MAX_SESSIONS, PREVIEW_TOTAL_BYTES,
};
use crate::commands::file_name;
use crate::state::{ensure_text, lock, stats, EditorState, Stats};

/// One merge segment for display. Text is a bounded preview;
/// the byte counts are exact, so a partial preview is never
/// shown as whole. Resolution choices still apply the exact
/// server-side text.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum MergeSegmentDto {
    Stable {
        text: String,
        truncated: bool,
        bytes: usize,
    },
    Conflict {
        index: usize,
        base: String,
        base_truncated: bool,
        base_bytes: usize,
        ours: String,
        ours_truncated: bool,
        ours_bytes: usize,
        theirs: String,
        theirs_truncated: bool,
        theirs_bytes: usize,
    },
}

/// A merge session as the panel renders it.
#[derive(Serialize)]
pub struct MergeSessionDto {
    pub id: u64,
    pub document_id: u64,
    pub document_name: String,
    pub base_name: String,
    pub theirs_name: String,
    pub conflicts: usize,
    pub segments: Vec<MergeSegmentDto>,
    /// Segments in the exact outcome, including any stable
    /// segments omitted from `segments` by the preview cap.
    pub segments_total: usize,
    /// Whether stable segments were omitted from `segments`
    /// by the preview segment cap. Conflicts are never
    /// omitted: a merge with more conflicts than the cap is
    /// refused when it starts.
    pub segments_truncated: bool,
}

/// One explicit conflict resolution from the panel.
/// Custom text is required for `custom` and refused for
/// the rest by the shape itself; a missing custom text is
/// malformed, never an implicit empty resolution.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ResolutionDto {
    Ours,
    Theirs,
    Base,
    Custom { custom: String },
}

/// The structural unit a merge runs at.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeUnitDto {
    Line,
    Block,
}

impl From<MergeUnitDto> for MergeUnit {
    fn from(unit: MergeUnitDto) -> Self {
        match unit {
            MergeUnitDto::Line => Self::Line,
            MergeUnitDto::Block => Self::Block,
        }
    }
}

/// What applying a merge did.
#[derive(Serialize)]
pub struct MergeApplyDto {
    pub stats: Stats,
    /// Whether the document text changed. A merge resolving
    /// to the current text changes nothing and says so.
    pub changed: bool,
}

fn segment_dto(index: &mut usize, segment: &MergeSegment, budget: &mut usize) -> MergeSegmentDto {
    match segment {
        MergeSegment::Stable { text, .. } => {
            let bytes = text.len();
            let (text, truncated) = preview(text, budget);
            MergeSegmentDto::Stable {
                text,
                truncated,
                bytes,
            }
        }
        MergeSegment::Conflict(conflict) => {
            let (base, base_truncated) = preview(&conflict.base, budget);
            let (ours, ours_truncated) = preview(&conflict.ours, budget);
            let (theirs, theirs_truncated) = preview(&conflict.theirs, budget);
            let dto = MergeSegmentDto::Conflict {
                index: *index,
                base,
                base_truncated,
                base_bytes: conflict.base.len(),
                ours,
                ours_truncated,
                ours_bytes: conflict.ours.len(),
                theirs,
                theirs_truncated,
                theirs_bytes: conflict.theirs.len(),
            };
            *index += 1;
            dto
        }
    }
}

pub(super) fn session_dto(id: u64, session: &MergeSession, total: usize) -> MergeSessionDto {
    let segments_total = session.outcome.segments().len();
    let conflicts = session.outcome.conflict_count();
    /* The segment count is capped as well as the preview
     * bytes: alternating changes can produce a segment per
     * line, and a DTO per segment is IPC and panel DOM the
     * byte budget never bounded. Every conflict is carried
     * (start_merge refuses a merge with more conflicts than
     * the cap, since a hidden conflict cannot be resolved);
     * stable segments fill the remaining slots in order and
     * the rest are reported through `segments_truncated`.
     * Applying uses the exact server-side outcome either way. */
    let mut stable_budget =
        MAX_PREVIEW_SEGMENTS.saturating_sub(conflicts.min(MAX_PREVIEW_SEGMENTS));
    let mut index = 0_usize;
    let mut budget = total;
    let mut segments = Vec::with_capacity(segments_total.min(MAX_PREVIEW_SEGMENTS));
    for segment in session.outcome.segments() {
        match segment {
            MergeSegment::Stable { .. } => {
                if stable_budget == 0 {
                    continue;
                }
                stable_budget -= 1;
            }
            MergeSegment::Conflict(_) => {
                if index >= MAX_PREVIEW_SEGMENTS {
                    index += 1;
                    continue;
                }
            }
        }
        segments.push(segment_dto(&mut index, segment, &mut budget));
    }
    MergeSessionDto {
        id,
        document_id: session.document_id,
        document_name: session.document_name.clone(),
        base_name: session.base_name.clone(),
        theirs_name: session.theirs_name.clone(),
        conflicts,
        segments_truncated: segments.len() < segments_total,
        segments,
        segments_total,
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
    unit: MergeUnitDto,
) -> Result<MergeSessionDto, String> {
    let state = state.inner().clone();
    let editor = editor.inner().clone();
    blocking(move || start_merge(&state, &editor, document_id, &base_path, &theirs_path, unit))
        .await
}
pub(super) fn start_merge(
    state: &ReviewState,
    editor: &EditorState,
    document_id: u64,
    base_path: &str,
    theirs_path: &str,
    unit: MergeUnitDto,
) -> Result<MergeSessionDto, String> {
    let (document_name, ours_text) = document_text(editor, document_id)?;
    let base_text = read_capped_text(base_path)?;
    let theirs_text = read_capped_text(theirs_path)?;
    let outcome = merge3(
        &base_text,
        &ours_text,
        &theirs_text,
        MergeOptions {
            unit: unit.into(),
            max_input_bytes: MAX_REVIEW_BYTES,
            /* The review surface holds a person waiting:
             * two seconds for the whole merge, not the
             * library default, and a work bound that rejects
             * a diff estimated too complex before it starts
             * instead of burning those two seconds and then
             * degrading. Expiry and excess are explicit
             * errors from the core, never a silently widened
             * whole-document conflict. */
            diff_deadline: Duration::from_secs(2),
            max_diff_work: 128 * 1024 * 1024,
            ..MergeOptions::default()
        },
    )
    .map_err(|error| error.to_string())?;
    /* Every conflict must reach the panel to be resolved, so
     * a merge with more conflicts than the preview segment
     * cap is refused here, explicitly, rather than stored
     * with conflicts the user can never see or resolve. */
    let conflicts = outcome.conflict_count();
    if conflicts > MAX_PREVIEW_SEGMENTS {
        return Err(format!(
            "merge has {conflicts} conflicts; review is bounded to \
             {MAX_PREVIEW_SEGMENTS} conflicts, resolve a smaller change first"
        ));
    }
    let session = Arc::new(MergeSession {
        document_id,
        document_name,
        base_name: file_name(std::path::Path::new(base_path)),
        theirs_name: file_name(std::path::Path::new(theirs_path)),
        ours_text,
        outcome,
    });
    let id = {
        let mut registry = state.registry()?;
        if registry.merges.len() >= MAX_SESSIONS {
            return Err("too many merge sessions; discard one first".to_owned());
        }
        registry.next_id += 1;
        let id = registry.next_id;
        registry.merges.insert(id, Arc::clone(&session));
        drop(registry);
        id
    };
    Ok(session_dto(id, &session, PREVIEW_TOTAL_BYTES))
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
    blocking(move || apply_merge(&state, &editor, session_id, &resolutions)).await
}
pub(super) fn apply_merge(
    state: &ReviewState,
    editor: &EditorState,
    session_id: u64,
    resolutions: &[ResolutionDto],
) -> Result<MergeApplyDto, String> {
    /* Custom text is bounded like every other review
     * input, per resolution and in total. */
    let mut custom_bytes = 0_usize;
    let resolutions = resolutions
        .iter()
        .map(|resolution| match resolution {
            ResolutionDto::Ours => Ok(Resolution::Ours),
            ResolutionDto::Theirs => Ok(Resolution::Theirs),
            ResolutionDto::Base => Ok(Resolution::Base),
            ResolutionDto::Custom { custom } => {
                custom_bytes += custom.len();
                if custom.len() > MAX_REVIEW_BYTES || custom_bytes > MAX_REVIEW_BYTES {
                    return Err(format!(
                        "custom resolutions exceed {MAX_REVIEW_BYTES} bytes in total"
                    ));
                }
                Ok(Resolution::Custom(custom.clone()))
            }
        })
        .collect::<Result<Vec<_>, String>>()?;
    /* Claimed atomically: a concurrent apply of the same
     * session finds nothing. A refused apply restores the
     * session so the user can review again instead of
     * losing the resolutions. */
    let session = state.take_merge(session_id)?;
    let result = apply_claimed(editor, &session, &resolutions);
    if result.is_err() {
        state.restore_merge(session_id, session);
    }
    result
}

fn apply_claimed(
    editor: &EditorState,
    session: &MergeSession,
    resolutions: &[Resolution],
) -> Result<MergeApplyDto, String> {
    let resolved = session
        .outcome
        .resolve(resolutions)
        .map_err(|error| error.to_string())?;
    let changed = resolved != session.ours_text;
    let mut documents = lock(editor)?;
    let open = documents.get_mut(session.document_id)?;
    ensure_text(open)?;
    if changed {
        let transaction = VerifiedTransaction::whole_document(&session.ours_text, resolved);
        open.document
            .apply_verified(&transaction)
            .map_err(|error| {
                format!(
                    "the document changed since the merge started; nothing was applied ({error})"
                )
            })?;
    } else if open.document.table().text().map_err(|e| e.to_string())? != session.ours_text {
        return Err("the document changed since the merge started; nothing was applied".to_owned());
    }
    let document_stats = stats(session.document_id, open);
    drop(documents);
    Ok(MergeApplyDto {
        stats: document_stats,
        changed,
    })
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
