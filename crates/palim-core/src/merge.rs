//! Structural three-way merge.
//!
//! [`merge3`] merges two descendants (`ours` and `theirs`) of a common
//! `base` at structural units: whole lines, or blank-line-separated
//! blocks. Changes that touch disjoint units are combined. Changes
//! that touch the same units differently are never guessed at and
//! never dropped: they come back as explicit [`MergeConflict`]
//! objects carrying the base, ours, and theirs text verbatim, for the
//! caller to present and resolve.
//!
//! The merge is deterministic: identical inputs produce identical
//! segments. Swapping `ours` and `theirs` swaps the sides of every
//! conflict and leaves a clean result unchanged. Conflict markers
//! are produced only when the caller explicitly asks for them with
//! [`MergeOutcome::render_with_markers`]; nothing is written into the
//! text implicitly.
//!
//! Resource use is bounded by [`MergeOptions`]: inputs past the byte
//! or unit limits are rejected before any splitting or diffing
//! (unit counting allocates nothing, so an oversized input is
//! refused without first building the unit vector the limit
//! exists to prevent), each diff runs under a shared deadline,
//! and a diff whose estimated work exceeds the configured bound
//! is rejected before it starts. A deadline expiry is an explicit
//! [`MergeError::DiffDeadlineExceeded`], never a silently coarsened
//! whole-document conflict: the caller decides whether to retry
//! with a larger bound, and no outcome is produced from a diff
//! that did not finish.

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::time::{Duration, Instant};

use similar::algorithms::{diff_deadline, DiffHook};
use similar::Algorithm;

/// Structural unit at which a merge compares and combines text.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MergeUnit {
    /// One unit per line, line terminator included. A final line
    /// without a terminator is its own unit, so adding or removing
    /// the trailing newline is a change to that unit.
    #[default]
    Line,
    /// One unit per block: consecutive lines up to and including the
    /// first blank line (empty, or spaces and tabs only). Editing
    /// anywhere inside a paragraph conflicts with any other edit to
    /// the same paragraph, which suits prose and configuration
    /// sections; it is too coarse for dense code.
    Block,
}

/// Bounds and unit selection for [`merge3`]. Every field is explicit;
/// there is no hidden fallback when a limit is exceeded, the merge
/// fails with [`MergeError::TooLarge`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MergeOptions {
    /// Structural unit to merge at.
    pub unit: MergeUnit,
    /// Maximum bytes accepted for each of base, ours, and theirs.
    pub max_input_bytes: usize,
    /// Maximum units accepted in each input.
    pub max_units: usize,
    /// Deadline for the whole merge, shared by both diffs.
    /// Expiry fails the merge with
    /// [`MergeError::DiffDeadlineExceeded`]; a partial diff is
    /// never presented as a coarser conflict, so the same inputs
    /// and bounds either merge exactly or fail explicitly.
    pub diff_deadline: Duration,
    /// Maximum estimated diff work for the whole merge, shared
    /// by both diffs. The estimate for one diff is
    /// `(base_units + side_units) * edit_distance_lower_bound`
    /// over the units left after trimming the common prefix and
    /// suffix, where the lower bound counts units the two sides
    /// do not share. A diff past the remaining bound fails with
    /// [`MergeError::DiffTooComplex`] before it starts instead of
    /// burning the whole deadline first. Middles sharing no unit
    /// at all need no diff (the exact change is a whole-middle
    /// replacement) and consume no work. The estimate is a lower
    /// bound, so reordered units can still reach the deadline;
    /// that expiry is likewise explicit.
    pub max_diff_work: usize,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            unit: MergeUnit::Line,
            max_input_bytes: 16 * 1024 * 1024,
            max_units: 200_000,
            diff_deadline: Duration::from_secs(5),
            max_diff_work: 512 * 1024 * 1024,
        }
    }
}

/// Why a merge or a resolution could not be produced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MergeError {
    /// An input exceeded a configured bound. `input` names which
    /// side: "base", "ours", or "theirs".
    TooLarge {
        /// Which input exceeded the bound.
        input: &'static str,
        /// Bytes in that input.
        bytes: usize,
        /// Units in that input.
        units: usize,
    },
    /// [`MergeOutcome::resolve`] received a number of resolutions
    /// different from the number of conflicts.
    ResolutionCount {
        /// Conflicts in the outcome.
        conflicts: usize,
        /// Resolutions supplied.
        resolutions: usize,
    },
    /// A conflict-marker label contained a line break, which would
    /// corrupt the marker format.
    InvalidLabel,
    /// A diff did not finish within
    /// [`MergeOptions::diff_deadline`]. No outcome is produced;
    /// retrying with a larger deadline is the caller's explicit
    /// choice.
    DiffDeadlineExceeded,
    /// A diff's estimated work exceeded the remaining
    /// [`MergeOptions::max_diff_work`] bound, so it was not
    /// started. `input` names which side: "ours" or "theirs".
    DiffTooComplex {
        /// Which side's diff exceeded the bound.
        input: &'static str,
        /// Estimated work for that diff.
        estimated_work: usize,
        /// Work bound remaining when it was rejected.
        max_diff_work: usize,
    },
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge {
                input,
                bytes,
                units,
            } => write!(
                f,
                "merge input {input} is too large: {bytes} bytes, {units} units"
            ),
            Self::ResolutionCount {
                conflicts,
                resolutions,
            } => write!(
                f,
                "merge has {conflicts} conflict(s) but {resolutions} resolution(s) were supplied"
            ),
            Self::InvalidLabel => {
                write!(f, "conflict marker label contains a line break")
            }
            Self::DiffDeadlineExceeded => {
                write!(f, "merge diff did not finish within its deadline")
            }
            Self::DiffTooComplex {
                input,
                estimated_work,
                max_diff_work,
            } => write!(
                f,
                "merge diff against {input} is too complex: \
                 estimated work {estimated_work} exceeds bound {max_diff_work}"
            ),
        }
    }
}

impl std::error::Error for MergeError {}

/// One region where both sides changed the same base units in
/// different ways. All three texts are verbatim; nothing from either
/// side is discarded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MergeConflict {
    /// The base text both sides started from. Empty when both sides
    /// inserted different text at the same point.
    pub base: String,
    /// What `ours` has in place of `base`.
    pub ours: String,
    /// What `theirs` has in place of `base`.
    pub theirs: String,
    /// Unit range in the base input this conflict covers.
    pub base_units: Range<usize>,
    /// Byte range in the base input this conflict covers.
    pub base_bytes: Range<usize>,
}

/// One piece of a merge outcome, in document order. The
/// `base_units` ranges of all segments partition the base units in
/// order: every base unit is accounted for exactly once.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MergeSegment {
    /// Text both sides agree on, or a change only one side made.
    Stable {
        /// The merged text for this region.
        text: String,
        /// Unit range in the base input this segment covers.
        base_units: Range<usize>,
    },
    /// A region needing an explicit resolution.
    Conflict(MergeConflict),
}

impl MergeSegment {
    /// Unit range in the base input this segment covers.
    #[must_use]
    pub fn base_units(&self) -> Range<usize> {
        match self {
            Self::Stable { base_units, .. } => base_units.clone(),
            Self::Conflict(conflict) => conflict.base_units.clone(),
        }
    }
}

/// How the caller resolves one conflict. Resolutions are supplied
/// in conflict order to [`MergeOutcome::resolve`]; there is no
/// default resolution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Resolution {
    /// Take the `ours` text.
    Ours,
    /// Take the `theirs` text.
    Theirs,
    /// Restore the `base` text, discarding both changes.
    Base,
    /// Take caller-supplied text, verbatim.
    Custom(String),
}

/// The result of [`merge3`]: ordered segments, some possibly
/// conflicts. A clean outcome renders directly; a conflicted one
/// renders only through explicit resolutions or explicit markers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MergeOutcome {
    segments: Vec<MergeSegment>,
}

impl MergeOutcome {
    /// All segments in document order.
    #[must_use]
    pub fn segments(&self) -> &[MergeSegment] {
        &self.segments
    }

    /// Every conflict, in document order.
    pub fn conflicts(&self) -> impl Iterator<Item = &MergeConflict> {
        self.segments.iter().filter_map(|segment| match segment {
            MergeSegment::Conflict(conflict) => Some(conflict),
            MergeSegment::Stable { .. } => None,
        })
    }

    /// Number of conflicts needing resolution.
    #[must_use]
    pub fn conflict_count(&self) -> usize {
        self.conflicts().count()
    }

    /// Whether the merge combined both sides with no conflicts.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.conflict_count() == 0
    }

    /// The merged text when the merge is clean, `None` when any
    /// conflict needs resolution. Never inserts markers implicitly.
    #[must_use]
    pub fn render_clean(&self) -> Option<String> {
        if !self.is_clean() {
            return None;
        }
        let mut out = String::new();
        for segment in &self.segments {
            if let MergeSegment::Stable { text, .. } = segment {
                out.push_str(text);
            }
        }
        Some(out)
    }

    /// The merged text with one explicit [`Resolution`] per
    /// conflict, in conflict order.
    ///
    /// # Errors
    ///
    /// Returns [`MergeError::ResolutionCount`] when the number of
    /// resolutions differs from the number of conflicts; a partial
    /// or padded resolution list is never guessed at.
    pub fn resolve(&self, resolutions: &[Resolution]) -> Result<String, MergeError> {
        let conflicts = self.conflict_count();
        if resolutions.len() != conflicts {
            return Err(MergeError::ResolutionCount {
                conflicts,
                resolutions: resolutions.len(),
            });
        }
        let mut out = String::new();
        let mut resolutions = resolutions.iter();
        for segment in &self.segments {
            match segment {
                MergeSegment::Stable { text, .. } => out.push_str(text),
                MergeSegment::Conflict(conflict) => {
                    let Some(resolution) = resolutions.next() else {
                        return Err(MergeError::ResolutionCount {
                            conflicts,
                            resolutions: conflicts - 1,
                        });
                    };
                    match resolution {
                        Resolution::Ours => out.push_str(&conflict.ours),
                        Resolution::Theirs => out.push_str(&conflict.theirs),
                        Resolution::Base => out.push_str(&conflict.base),
                        Resolution::Custom(text) => out.push_str(text),
                    }
                }
            }
        }
        Ok(out)
    }

    /// The merged text with git-style conflict markers, produced
    /// only because the caller asked for this rendering:
    ///
    /// ```text
    /// <<<<<<< ours-label
    /// ours text
    /// =======
    /// theirs text
    /// >>>>>>> theirs-label
    /// ```
    ///
    /// A conflict side that does not end with a newline gains one
    /// before the following marker, so markers always start a line.
    /// The base text is not included; use [`MergeOutcome::conflicts`]
    /// when it is needed.
    ///
    /// # Errors
    ///
    /// Returns [`MergeError::InvalidLabel`] when a label contains a
    /// line break.
    pub fn render_with_markers(
        &self,
        ours_label: &str,
        theirs_label: &str,
    ) -> Result<String, MergeError> {
        if [ours_label, theirs_label]
            .iter()
            .any(|label| label.contains(['\n', '\r']))
        {
            return Err(MergeError::InvalidLabel);
        }
        let mut out = String::new();
        for segment in &self.segments {
            match segment {
                MergeSegment::Stable { text, .. } => out.push_str(text),
                MergeSegment::Conflict(conflict) => {
                    out.push_str("<<<<<<< ");
                    out.push_str(ours_label);
                    out.push('\n');
                    push_terminated(&mut out, &conflict.ours);
                    out.push_str("=======\n");
                    push_terminated(&mut out, &conflict.theirs);
                    out.push_str(">>>>>>> ");
                    out.push_str(theirs_label);
                    out.push('\n');
                }
            }
        }
        Ok(out)
    }
}

fn push_terminated(out: &mut String, text: &str) {
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        out.push('\n');
    }
}

/// One side's change against the base: base units `base` replaced by
/// the side's units `replacement`. An empty `base` range is a pure
/// insertion at that point; an empty `replacement` is a deletion.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Change {
    base: Range<usize>,
    replacement: Range<usize>,
    ours: bool,
}

/// Merges `ours` and `theirs`, both derived from `base`, at the
/// structural unit named in `options`.
///
/// Disjoint changes combine, including changes to adjacent units.
/// Identical changes on both sides are taken once. Overlapping
/// changes, and different insertions at the same point, become
/// [`MergeConflict`]s preserving all three texts verbatim. An
/// insertion at the boundary of the other side's change combines
/// with it, ordered before a change starting at the same point and
/// after a change ending there.
///
/// # Errors
///
/// Returns [`MergeError::TooLarge`] when any input exceeds the byte
/// or unit bound in `options`,
/// [`MergeError::DiffTooComplex`] when a diff's estimated work
/// exceeds the work bound, and
/// [`MergeError::DiffDeadlineExceeded`] when a diff does not
/// finish within the deadline. No partial outcome is produced.
pub fn merge3(
    base: &str,
    ours: &str,
    theirs: &str,
    options: MergeOptions,
) -> Result<MergeOutcome, MergeError> {
    /* Limits first, splitting after: splitting an oversized
     * input would allocate the very unit vector (one slice per
     * line) the limits exist to bound, so a hostile input of
     * millions of tiny lines could exhaust memory before being
     * rejected. Counting units allocates nothing. Inputs are
     * checked in base, ours, theirs order and the first
     * offender is reported with its exact byte and unit
     * counts. */
    let mut counts = [0_usize; 3];
    for (index, (input, text)) in [("base", base), ("ours", ours), ("theirs", theirs)]
        .into_iter()
        .enumerate()
    {
        let units = count_units(text, options.unit);
        counts[index] = units;
        if text.len() > options.max_input_bytes || units > options.max_units {
            return Err(MergeError::TooLarge {
                input,
                bytes: text.len(),
                units,
            });
        }
    }
    let base_units = split_units(base, options.unit, counts[0]);
    let ours_units = split_units(ours, options.unit, counts[1]);
    let theirs_units = split_units(theirs, options.unit, counts[2]);

    /* One deadline and one work bound for the whole merge,
     * shared by both diffs: per-diff bounds double the time a
     * hostile input can hold the review surface. The second
     * diff gets whatever the first left. */
    let deadline = Instant::now().checked_add(options.diff_deadline);
    let mut work = options.max_diff_work;
    let mut changes = diff_changes(&base_units, &ours_units, true, deadline, &mut work)?;
    changes.extend(diff_changes(
        &base_units,
        &theirs_units,
        false,
        deadline,
        &mut work,
    )?);
    /* Document order; at one point an insertion precedes a change
     * starting there, so "insert before line N" stays before the
     * other side's replacement of line N. */
    changes.sort_by(|a, b| {
        a.base
            .start
            .cmp(&b.base.start)
            .then(a.base.end.cmp(&b.base.end))
            .then(b.ours.cmp(&a.ours))
    });

    Ok(build_outcome(
        &base_units,
        &ours_units,
        &theirs_units,
        &changes,
    ))
}

/// Groups sorted changes into stable segments and conflicts:
/// changes that must be decided together form one group, and
/// a group both sides made identically, or only one side
/// made, is stable; anything else is a conflict carrying all
/// three texts.
fn build_outcome(
    base_units: &[&str],
    ours_units: &[&str],
    theirs_units: &[&str],
    changes: &[Change],
) -> MergeOutcome {
    let byte_offsets = unit_byte_offsets(base_units);
    let mut segments: Vec<MergeSegment> = Vec::new();
    let mut cursor = 0_usize;
    let mut index = 0_usize;
    while index < changes.len() {
        let group_start = changes[index].base.start;
        let mut group_end = changes[index].base.end;
        let mut group_last = index;
        while group_last + 1 < changes.len()
            && overlaps(
                &changes[group_last + 1],
                group_start,
                group_end,
                &changes[group_last],
            )
        {
            group_last += 1;
            group_end = group_end.max(changes[group_last].base.end);
        }
        if group_start > cursor {
            push_stable(
                &mut segments,
                &base_units[cursor..group_start],
                cursor..group_start,
            );
        }
        let group = &changes[index..=group_last];
        let base_text = join(&base_units[group_start..group_end]);
        let ours_text = side_text(group, true, base_units, ours_units, group_start, group_end);
        let theirs_text = side_text(
            group,
            false,
            base_units,
            theirs_units,
            group_start,
            group_end,
        );
        if ours_text == theirs_text {
            push_stable_text(&mut segments, ours_text, group_start..group_end);
        } else if ours_text == base_text {
            push_stable_text(&mut segments, theirs_text, group_start..group_end);
        } else if theirs_text == base_text {
            push_stable_text(&mut segments, ours_text, group_start..group_end);
        } else {
            segments.push(MergeSegment::Conflict(MergeConflict {
                base: base_text,
                ours: ours_text,
                theirs: theirs_text,
                base_units: group_start..group_end,
                base_bytes: byte_offsets[group_start]..byte_offsets[group_end],
            }));
        }
        cursor = group_end;
        index = group_last + 1;
    }
    if cursor < base_units.len() {
        push_stable(
            &mut segments,
            &base_units[cursor..],
            cursor..base_units.len(),
        );
    }
    MergeOutcome { segments }
}

/// Whether `change` must be decided together with the group
/// spanning `group_start..group_end`, whose last member in
/// sorted order is `group_last`: their base ranges share a
/// unit, both insert at the same point, or one inserts
/// strictly inside the other's replaced range. Boundary
/// insertions stay separate so they can combine with the
/// neighbouring change.
///
/// This is O(1), not a scan of the group: changes are sorted
/// by start, then end, so an insertion strictly inside any
/// member range is strictly inside the group span and the
/// span test catches it; a member insertion strictly inside
/// `change` would need a start greater than `change`'s, which
/// sorting rules out for an earlier member; and a member
/// insertion at `change`'s point that the span test misses
/// (the group is insertions at that point, or ends there)
/// is necessarily the group's last member, because any later
/// member would sort after `change` itself. Scanning the
/// group per candidate made grouping quadratic in the number
/// of changes when one group spanned the document.
fn overlaps(change: &Change, group_start: usize, group_end: usize, group_last: &Change) -> bool {
    if change.base.start < group_end && group_start < change.base.end {
        return true;
    }
    change.base.is_empty()
        && group_last.base.is_empty()
        && group_last.base.start == change.base.start
}

/// What one side has over the group span: its own changes applied,
/// base units elsewhere.
fn side_text(
    group: &[Change],
    ours: bool,
    base_units: &[&str],
    side_units: &[&str],
    group_start: usize,
    group_end: usize,
) -> String {
    let mut out = String::new();
    let mut cursor = group_start;
    for change in group.iter().filter(|change| change.ours == ours) {
        if change.base.start > cursor {
            out.push_str(&join(&base_units[cursor..change.base.start]));
        }
        out.push_str(&join(&side_units[change.replacement.clone()]));
        cursor = cursor.max(change.base.end);
    }
    if group_end > cursor {
        out.push_str(&join(&base_units[cursor..group_end]));
    }
    out
}

fn push_stable(segments: &mut Vec<MergeSegment>, units: &[&str], base_units: Range<usize>) {
    push_stable_text(segments, join(units), base_units);
}

/// Appends a stable segment, merging with a directly preceding one
/// so segment boundaries mark decisions, not diff artefacts. Empty
/// text still records its base range unless it can fold into the
/// previous segment; a leading empty segment is kept so the ranges
/// visibly partition the base.
fn push_stable_text(segments: &mut Vec<MergeSegment>, text: String, base_units: Range<usize>) {
    if let Some(MergeSegment::Stable {
        text: previous,
        base_units: previous_range,
    }) = segments.last_mut()
    {
        if previous_range.end == base_units.start {
            previous.push_str(&text);
            previous_range.end = base_units.end;
            return;
        }
    }
    segments.push(MergeSegment::Stable { text, base_units });
}

fn join(units: &[&str]) -> String {
    let mut out = String::with_capacity(units.iter().map(|unit| unit.len()).sum());
    for unit in units {
        out.push_str(unit);
    }
    out
}

/// Number of structural units in `text`, counted without
/// allocating: exactly `split_units(text, unit).len()`, so the
/// limits in [`merge3`] can be enforced before the unit vector
/// exists.
fn count_units(text: &str, unit: MergeUnit) -> usize {
    match unit {
        MergeUnit::Line => {
            memchr::memchr_iter(b'\n', text.as_bytes()).count()
                + usize::from(!text.is_empty() && !text.ends_with('\n'))
        }
        MergeUnit::Block => {
            let mut blocks = 0_usize;
            let mut block_start = 0_usize;
            let mut line_start = 0_usize;
            for newline in memchr::memchr_iter(b'\n', text.as_bytes()) {
                if is_blank(&text[line_start..=newline]) {
                    blocks += 1;
                    block_start = newline + 1;
                }
                line_start = newline + 1;
            }
            blocks + usize::from(block_start < text.len())
        }
    }
}

/// Splits `text` into structural units that concatenate back to
/// `text` exactly, terminators included. `capacity` is the unit
/// count from [`count_units`], already checked against the
/// caller's bound, so the vector is sized once.
///
/// Block splitting scans lines without materializing them: a
/// block input can hold millions of lines inside a handful of
/// blocks (one paragraph with no blank line), and building a
/// slice per line first allocated exactly what the unit bound
/// was supposed to prevent, because the bound counts blocks,
/// not lines.
fn split_units(text: &str, unit: MergeUnit, capacity: usize) -> Vec<&str> {
    let mut units = Vec::with_capacity(capacity);
    match unit {
        MergeUnit::Line => {
            let mut start = 0_usize;
            for newline in memchr::memchr_iter(b'\n', text.as_bytes()) {
                units.push(&text[start..=newline]);
                start = newline + 1;
            }
            if start < text.len() {
                units.push(&text[start..]);
            }
        }
        MergeUnit::Block => {
            let mut block_start = 0_usize;
            let mut line_start = 0_usize;
            for newline in memchr::memchr_iter(b'\n', text.as_bytes()) {
                if is_blank(&text[line_start..=newline]) {
                    units.push(&text[block_start..=newline]);
                    block_start = newline + 1;
                }
                line_start = newline + 1;
            }
            if block_start < text.len() {
                units.push(&text[block_start..]);
            }
        }
    }
    units
}

fn is_blank(line: &str) -> bool {
    line.trim_end_matches(['\n', '\r'])
        .bytes()
        .all(|byte| byte == b' ' || byte == b'\t')
}

/// Byte offset of each unit start, plus the total length.
fn unit_byte_offsets(units: &[&str]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(units.len() + 1);
    let mut offset = 0_usize;
    for unit in units {
        offsets.push(offset);
        offset += unit.len();
    }
    offsets.push(offset);
    offsets
}

struct ChangeCapture {
    changes: Vec<(Range<usize>, Range<usize>)>,
    pending: Option<(Range<usize>, Range<usize>)>,
}
impl ChangeCapture {
    const fn extend(&mut self, base: Range<usize>, replacement: Range<usize>) {
        match &mut self.pending {
            Some((pending_base, pending_replacement)) => {
                pending_base.end = base.end;
                pending_replacement.end = replacement.end;
            }
            None => self.pending = Some((base, replacement)),
        }
    }
    fn flush(&mut self) {
        if let Some(change) = self.pending.take() {
            self.changes.push(change);
        }
    }
}
impl DiffHook for ChangeCapture {
    type Error = std::convert::Infallible;

    fn equal(
        &mut self,
        _old_index: usize,
        _new_index: usize,
        _len: usize,
    ) -> Result<(), Self::Error> {
        self.flush();
        Ok(())
    }

    fn delete(
        &mut self,
        old_index: usize,
        old_len: usize,
        new_index: usize,
    ) -> Result<(), Self::Error> {
        self.extend(old_index..old_index + old_len, new_index..new_index);
        Ok(())
    }

    fn insert(
        &mut self,
        old_index: usize,
        new_index: usize,
        new_len: usize,
    ) -> Result<(), Self::Error> {
        self.extend(old_index..old_index, new_index..new_index + new_len);
        Ok(())
    }
}

/// Diffs base against one side and returns its changes.
///
/// The common prefix and suffix are trimmed first, so a small
/// edit in a huge document diffs only its neighbourhood. A
/// middle sharing no unit with the base middle needs no diff
/// at all: the exact change is one whole-middle replacement,
/// however large the rewrite. Otherwise the estimated work
/// is checked against the remaining bound before Myers runs,
/// and a deadline expiry is an explicit error, never the
/// coarser replacement the diff library substitutes when its
/// deadline passes.
///
/// `RawMyers` is used deliberately: similar 3's Myers applies
/// heuristics that can trade a shortest edit script for bounded
/// work, which would change alignments (and therefore conflict
/// boundaries) on difficult inputs; the work and deadline bounds
/// above already cap the raw search. The compacting capture is
/// likewise avoided: compaction slides change boundaries across repeated
/// units, which can emit operations whose old and new ranges are
/// not monotonic together. A merge needs one consistent alignment,
/// so contiguous delete/insert runs are coalesced here into a
/// single change instead.
fn diff_changes(
    base_units: &[&str],
    side_units: &[&str],
    ours: bool,
    deadline: Option<Instant>,
    work: &mut usize,
) -> Result<Vec<Change>, MergeError> {
    let mut prefix = 0_usize;
    while prefix < base_units.len()
        && prefix < side_units.len()
        && base_units[prefix] == side_units[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0_usize;
    while suffix < base_units.len() - prefix
        && suffix < side_units.len() - prefix
        && base_units[base_units.len() - 1 - suffix] == side_units[side_units.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let base_middle = &base_units[prefix..base_units.len() - suffix];
    let side_middle = &side_units[prefix..side_units.len() - suffix];
    let whole_middle = || {
        vec![Change {
            base: prefix..base_units.len() - suffix,
            replacement: prefix..side_units.len() - suffix,
            ours,
        }]
    };
    if base_middle.is_empty() && side_middle.is_empty() {
        return Ok(Vec::new());
    }
    if base_middle.is_empty() || side_middle.is_empty() {
        return Ok(whole_middle());
    }
    let common = common_units(base_middle, side_middle);
    if common == 0 {
        return Ok(whole_middle());
    }
    /* Edit distance is at least the units neither side shares;
     * Myers work grows with units times distance, so that
     * product is the estimate charged against the bound. */
    let total = base_middle.len() + side_middle.len();
    let distance = total - 2 * common;
    let estimated_work = total.saturating_mul(distance);
    if estimated_work > *work {
        return Err(MergeError::DiffTooComplex {
            input: if ours { "ours" } else { "theirs" },
            estimated_work,
            max_diff_work: *work,
        });
    }
    *work -= estimated_work;
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        return Err(MergeError::DiffDeadlineExceeded);
    }
    let mut capture = ChangeCapture {
        changes: Vec::new(),
        pending: None,
    };
    let _ = diff_deadline(
        Algorithm::RawMyers,
        &mut capture,
        base_middle,
        0..base_middle.len(),
        side_middle,
        0..side_middle.len(),
        deadline,
    );
    capture.flush();
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        /* The diff library substitutes a whole-range
         * replacement when its deadline passes mid-diff.
         * Presenting that as a merge outcome would silently
         * widen conflicts (to the whole document, when it
         * happens at the top level) and make the result
         * depend on machine speed, so expiry is reported
         * instead and no outcome is produced. */
        return Err(MergeError::DiffDeadlineExceeded);
    }
    if !alignment_is_consistent(base_middle, side_middle, &capture.changes) {
        /* Defensive: a diff that does not reconstruct the side
         * exactly (a future similar change) degrades to one
         * whole-middle change. That can widen a conflict; it
         * can never lose text. */
        return Ok(whole_middle());
    }
    Ok(capture
        .changes
        .into_iter()
        .map(|(base, replacement)| Change {
            base: base.start + prefix..base.end + prefix,
            replacement: replacement.start + prefix..replacement.end + prefix,
            ours,
        })
        .collect())
}

/// Units the two middles share, counting multiplicity: the
/// size of their multiset intersection, an upper bound on any
/// common subsequence and therefore the source of the edit
/// distance lower bound in [`diff_changes`].
fn common_units(base_middle: &[&str], side_middle: &[&str]) -> usize {
    /* Count the smaller middle, probe with the larger, so the
     * map holds at most the smaller side's distinct units. */
    let (counted, probed) = if base_middle.len() <= side_middle.len() {
        (base_middle, side_middle)
    } else {
        (side_middle, base_middle)
    };
    let mut counts: HashMap<&str, usize> = HashMap::with_capacity(counted.len());
    for unit in counted {
        *counts.entry(unit).or_insert(0) += 1;
    }
    let mut common = 0_usize;
    for unit in probed {
        if let Some(count) = counts.get_mut(unit) {
            if *count > 0 {
                *count -= 1;
                common += 1;
            }
        }
    }
    common
}

/// Whether `changes` form a consistent alignment: ranges are in
/// bounds and monotonic, and the unchanged gaps between them are
/// identical in base and side, so applying the changes to the
/// base reconstructs the side exactly.
fn alignment_is_consistent(
    base_units: &[&str],
    side_units: &[&str],
    changes: &[(Range<usize>, Range<usize>)],
) -> bool {
    let (mut base_cursor, mut side_cursor) = (0_usize, 0_usize);
    for (base, replacement) in changes {
        if base.start < base_cursor
            || replacement.start < side_cursor
            || base.end > base_units.len()
            || replacement.end > side_units.len()
            || base.start > base.end
            || replacement.start > replacement.end
        {
            return false;
        }
        let gap = base.start - base_cursor;
        if replacement.start - side_cursor != gap
            || base_units[base_cursor..base.start] != side_units[side_cursor..replacement.start]
        {
            return false;
        }
        base_cursor = base.end;
        side_cursor = replacement.end;
    }
    base_units.len() - base_cursor == side_units.len() - side_cursor
        && base_units[base_cursor..] == side_units[side_cursor..]
}

#[cfg(test)]
mod tests {
    use super::{count_units, overlaps, split_units, Change, MergeUnit};

    #[test]
    fn count_units_matches_split_units_without_allocating() {
        let corpus = [
            "",
            "x",
            "x\n",
            "\n",
            "\n\n\n",
            "a\nb\nc",
            "a\nb\nc\n",
            "a\r\nb\r\n",
            "one\ntwo\n\nthree\nfour\n",
            "one\ntwo\n\nthree",
            "  \n\t\nx",
            "x\n  \n\ny\n\n",
            "no newline at all",
            "\u{00e9}\n\u{00e9}",
        ];
        for text in corpus {
            for unit in [MergeUnit::Line, MergeUnit::Block] {
                assert_eq!(
                    count_units(text, unit),
                    split_units(text, unit, count_units(text, unit)).len(),
                    "count mismatch for {text:?} at {unit:?}"
                );
                assert_eq!(split_units(text, unit, 0).concat(), text);
            }
        }
    }
    /// The O(1) grouping predicate must group exactly as the
    /// original per-member scan did, on every generated change
    /// list: grouping decides what conflicts, so a divergence
    /// is a merge-semantics change, not a performance detail.
    #[test]
    fn grouping_matches_the_naive_member_scan() {
        fn naive(change: &Change, group_start: usize, group_end: usize, group: &[Change]) -> bool {
            if change.base.start < group_end && group_start < change.base.end {
                return true;
            }
            group.iter().any(|member| {
                let same_insertion = member.base.is_empty()
                    && change.base.is_empty()
                    && member.base.start == change.base.start;
                let inside = |point: usize, range: &std::ops::Range<usize>| {
                    range.start < point && point < range.end
                };
                same_insertion
                    || (change.base.is_empty() && inside(change.base.start, &member.base))
                    || (member.base.is_empty() && inside(member.base.start, &change.base))
            })
        }
        fn groups(changes: &[Change], fast: bool) -> Vec<(usize, usize)> {
            let mut grouped = Vec::new();
            let mut index = 0_usize;
            while index < changes.len() {
                let group_start = changes[index].base.start;
                let mut group_end = changes[index].base.end;
                let mut group_last = index;
                while group_last + 1 < changes.len() {
                    let candidate = &changes[group_last + 1];
                    let joined = if fast {
                        overlaps(candidate, group_start, group_end, &changes[group_last])
                    } else {
                        naive(
                            candidate,
                            group_start,
                            group_end,
                            &changes[index..=group_last],
                        )
                    };
                    if !joined {
                        break;
                    }
                    group_last += 1;
                    group_end = group_end.max(changes[group_last].base.end);
                }
                grouped.push((index, group_last));
                index = group_last + 1;
            }
            grouped
        }
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..2_000 {
            let count = (next() % 24) as usize;
            let mut changes: Vec<Change> = (0..count)
                .map(|_| {
                    let start = (next() % 12) as usize;
                    let length = (next() % 4) as usize;
                    Change {
                        base: start..start + length,
                        replacement: 0..0,
                        ours: next() % 2 == 0,
                    }
                })
                .collect();
            changes.sort_by(|a, b| {
                a.base
                    .start
                    .cmp(&b.base.start)
                    .then(a.base.end.cmp(&b.base.end))
                    .then(b.ours.cmp(&a.ours))
            });
            assert_eq!(
                groups(&changes, true),
                groups(&changes, false),
                "grouping diverged for {changes:?}"
            );
        }
    }
}
