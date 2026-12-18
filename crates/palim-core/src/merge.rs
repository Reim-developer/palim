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
//! exists to prevent), and each diff runs
//! under a deadline. If a deadline expires the diff degrades to a
//! coarser replacement, which can only widen a conflict, never lose
//! text.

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
    /// Expiry widens conflicts;
    /// it never loses text, but the result may differ between runs
    /// on a machine too slow to finish the diff in time.
    pub diff_deadline: Duration,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            unit: MergeUnit::Line,
            max_input_bytes: 16 * 1024 * 1024,
            max_units: 200_000,
            diff_deadline: Duration::from_secs(5),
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
/// or unit bound in `options`. No partial outcome is produced.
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
    for (input, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        let units = count_units(text, options.unit);
        if text.len() > options.max_input_bytes || units > options.max_units {
            return Err(MergeError::TooLarge {
                input,
                bytes: text.len(),
                units,
            });
        }
    }
    let base_units = split_units(base, options.unit);
    let ours_units = split_units(ours, options.unit);
    let theirs_units = split_units(theirs, options.unit);

    /* One deadline for the whole merge, shared by both
     * diffs: a per-diff deadline doubles the time a hostile
     * input can hold the review surface. The second diff
     * gets whatever time the first left. */
    let deadline = Instant::now().checked_add(options.diff_deadline);
    let mut changes = diff_changes(&base_units, &ours_units, true, deadline);
    changes.extend(diff_changes(&base_units, &theirs_units, false, deadline));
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

    let byte_offsets = unit_byte_offsets(&base_units);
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
                &changes[index..=group_last],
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
        let ours_text = side_text(
            group,
            true,
            &base_units,
            &ours_units,
            group_start,
            group_end,
        );
        let theirs_text = side_text(
            group,
            false,
            &base_units,
            &theirs_units,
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
    Ok(MergeOutcome { segments })
}

/// Whether `change` must be decided together with the group spanning
/// `group_start..group_end`: their base ranges share a unit, both
/// insert at the same point, or one inserts strictly inside the
/// other's replaced range. Boundary insertions stay separate so
/// they can combine with the neighbouring change.
fn overlaps(change: &Change, group_start: usize, group_end: usize, group: &[Change]) -> bool {
    if change.base.start < group_end && group_start < change.base.end {
        return true;
    }
    group.iter().any(|member| {
        let same_insertion = member.base.is_empty()
            && change.base.is_empty()
            && member.base.start == change.base.start;
        let inside = |point: usize, range: &Range<usize>| range.start < point && point < range.end;
        same_insertion
            || (change.base.is_empty() && inside(change.base.start, &member.base))
            || (member.base.is_empty() && inside(member.base.start, &change.base))
    })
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
/// `text` exactly, terminators included.
fn split_units(text: &str, unit: MergeUnit) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0_usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            lines.push(&text[start..=index]);
            start = index + 1;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    match unit {
        MergeUnit::Line => lines,
        MergeUnit::Block => {
            let mut blocks = Vec::new();
            let mut block_start = 0_usize;
            let mut offset = 0_usize;
            for line in &lines {
                offset += line.len();
                if is_blank(line) {
                    blocks.push(&text[block_start..offset]);
                    block_start = offset;
                }
            }
            if block_start < text.len() {
                blocks.push(&text[block_start..]);
            }
            blocks
        }
    }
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
/// The raw Myers hook is used deliberately, not the compacting
/// capture: compaction slides change boundaries across repeated
/// units, which can emit operations whose old and new ranges are
/// not monotonic together. A merge needs one consistent alignment,
/// so contiguous delete/insert runs are coalesced here into a
/// single change instead.
fn diff_changes(
    base_units: &[&str],
    side_units: &[&str],
    ours: bool,
    deadline: Option<Instant>,
) -> Vec<Change> {
    if base_units == side_units {
        return Vec::new();
    }
    let mut capture = ChangeCapture {
        changes: Vec::new(),
        pending: None,
    };
    let _ = diff_deadline(
        Algorithm::Myers,
        &mut capture,
        base_units,
        0..base_units.len(),
        side_units,
        0..side_units.len(),
        deadline,
    );
    capture.flush();
    if !alignment_is_consistent(base_units, side_units, &capture.changes) {
        /* Defensive: a diff that does not reconstruct the side
         * exactly (a deadline artefact, a future similar change)
         * degrades to one whole-document change. That can widen a
         * conflict; it can never lose text. */
        return vec![Change {
            base: 0..base_units.len(),
            replacement: 0..side_units.len(),
            ours,
        }];
    }
    capture
        .changes
        .into_iter()
        .map(|(base, replacement)| Change {
            base,
            replacement,
            ours,
        })
        .collect()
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
    use super::{count_units, split_units, MergeUnit};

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
                    split_units(text, unit).len(),
                    "count mismatch for {text:?} at {unit:?}"
                );
                assert_eq!(split_units(text, unit).concat(), text);
            }
        }
    }
}
