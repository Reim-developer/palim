//! Structural merge and verified agent transaction tests: unit
//! cases, deterministic property-style sweeps, and a hostile corpus.
//! The random sweeps use a fixed-seed xorshift so failures reproduce
//! exactly; invariants, not snapshots, are asserted there.

use std::fs;
use std::path::PathBuf;

use palim_core::{
    merge3, ContentHash, Document, DocumentPlan, FailureKind, MergeError, MergeOptions,
    MergeOutcome, MergeSegment, MergeUnit, MultiDocumentTransaction, PieceTable, Resolution,
    TransactionError, TransactionLimits, VerifiedEdit, VerifiedTransaction,
};

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge3(base, ours, theirs, MergeOptions::default()).unwrap()
}

fn clean(base: &str, ours: &str, theirs: &str) -> String {
    merge(base, ours, theirs)
        .render_clean()
        .expect("merge should be clean")
}

/// Segment base ranges partition the base units in order: no base
/// unit is lost or double-counted, whatever the outcome.
fn assert_partition(outcome: &MergeOutcome, base: &str, unit: MergeUnit) {
    let base_units = match unit {
        MergeUnit::Line => {
            base.matches('\n').count() + usize::from(!base.is_empty() && !base.ends_with('\n'))
        }
        MergeUnit::Block => {
            let mut blocks = 0;
            let mut in_block = false;
            for line in base.split_inclusive('\n') {
                in_block = true;
                if line.trim_end_matches(['\n', '\r']).trim().is_empty() {
                    blocks += 1;
                    in_block = false;
                }
            }
            blocks + usize::from(in_block)
        }
    };
    let mut cursor = 0;
    for segment in outcome.segments() {
        let range = segment.base_units();
        assert_eq!(range.start, cursor, "gap or overlap at {segment:?}");
        assert!(range.end >= range.start);
        cursor = range.end;
    }
    assert_eq!(cursor, base_units, "base units not fully accounted for");
}

#[test]
fn disjoint_and_adjacent_changes_combine() {
    assert_eq!(
        clean("a\nb\nc\nd\n", "A\nb\nc\nd\n", "a\nb\nc\nD\n"),
        "A\nb\nc\nD\n"
    );
    /* Adjacent units: no stable line between the changes, still
     * unambiguous because units are identified, not positions. */
    assert_eq!(clean("a\nb\nc\n", "A\nb\nc\n", "a\nB\nc\n"), "A\nB\nc\n");
}

#[test]
fn identical_changes_are_taken_once() {
    assert_eq!(clean("a\nb\n", "a\nB\n", "a\nB\n"), "a\nB\n");
    assert_eq!(clean("a\n", "x\na\n", "x\na\n"), "x\na\n");
    assert_eq!(clean("a\nb\n", "a\n", "a\n"), "a\n");
}

#[test]
fn one_sided_changes_pass_through() {
    assert_eq!(clean("a\nb\n", "a\nb\n", "x\ny\nz\n"), "x\ny\nz\n");
    assert_eq!(clean("a\nb\n", "x\ny\nz\n", "a\nb\n"), "x\ny\nz\n");
    assert_eq!(clean("", "", "new\n"), "new\n");
    assert_eq!(clean("gone\n", "", ""), "");
}

#[test]
fn overlapping_changes_conflict_and_preserve_everything() {
    let outcome = merge("a\nb\nc\n", "a\nOURS\nc\n", "a\nTHEIRS\nc\n");
    assert!(!outcome.is_clean());
    assert_eq!(outcome.render_clean(), None);
    let conflicts: Vec<_> = outcome.conflicts().collect();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].base, "b\n");
    assert_eq!(conflicts[0].ours, "OURS\n");
    assert_eq!(conflicts[0].theirs, "THEIRS\n");
    assert_eq!(conflicts[0].base_units, 1..2);
    assert_eq!(conflicts[0].base_bytes, 2..4);
    assert_partition(&outcome, "a\nb\nc\n", MergeUnit::Line);
}

#[test]
fn delete_against_edit_conflicts() {
    let outcome = merge("a\nb\nc\n", "a\nc\n", "a\nB\nc\n");
    let conflict = outcome.conflicts().next().unwrap();
    assert_eq!(conflict.base, "b\n");
    assert_eq!(conflict.ours, "");
    assert_eq!(conflict.theirs, "B\n");
}

#[test]
fn different_insertions_at_one_point_conflict() {
    let outcome = merge("a\nb\n", "a\nours\nb\n", "a\ntheirs\nb\n");
    let conflict = outcome.conflicts().next().unwrap();
    assert_eq!(conflict.base, "");
    assert_eq!(conflict.ours, "ours\n");
    assert_eq!(conflict.theirs, "theirs\n");
    assert_eq!(conflict.base_units, 1..1);
    assert_eq!(conflict.base_bytes, 2..2);
}

#[test]
fn boundary_insertions_combine_with_neighbouring_change() {
    /* Insert before a line the other side replaces: insert first. */
    assert_eq!(clean("a\nb\n", "a\nnew\nb\n", "a\nB\n"), "a\nnew\nB\n");
    /* Insert after a line the other side replaces. */
    assert_eq!(
        clean("a\nb\nc\n", "a\nb\nnew\nc\n", "a\nB\nc\n"),
        "a\nB\nnew\nc\n"
    );
}

#[test]
fn empty_base_both_sides_add() {
    assert_eq!(clean("", "same\n", "same\n"), "same\n");
    let outcome = merge("", "ours\n", "theirs\n");
    assert_eq!(outcome.conflict_count(), 1);
    assert_partition(&outcome, "", MergeUnit::Line);
}

#[test]
fn trailing_newline_and_crlf_are_significant() {
    /* Adding the trailing newline is a change to the last unit. */
    assert_eq!(clean("a\nb", "a\nb\n", "A\nb"), "A\nb\n");
    let outcome = merge("a\nb", "a\nb\n", "a\nB");
    assert_eq!(outcome.conflict_count(), 1);
    /* CRLF terminators survive verbatim. */
    assert_eq!(
        clean("a\r\nb\r\n", "A\r\nb\r\n", "a\r\nB\r\n"),
        "A\r\nB\r\n"
    );
}

#[test]
fn block_unit_conflicts_where_line_unit_combines() {
    let base = "one\ntwo\n\nthree\nfour\n";
    let ours = "ONE\ntwo\n\nthree\nfour\n";
    let theirs = "one\nTWO\n\nthree\nfour\n";
    assert_eq!(clean(base, ours, theirs), "ONE\nTWO\n\nthree\nfour\n");
    let blocked = merge3(
        base,
        ours,
        theirs,
        MergeOptions {
            unit: MergeUnit::Block,
            ..MergeOptions::default()
        },
    )
    .unwrap();
    assert_eq!(blocked.conflict_count(), 1);
    let conflict = blocked.conflicts().next().unwrap();
    assert_eq!(conflict.base, "one\ntwo\n\n");
    assert_partition(&blocked, base, MergeUnit::Block);
    /* Different paragraphs combine at block granularity. */
    let theirs_far = "one\ntwo\n\nthree\nFOUR\n";
    let combined = merge3(
        base,
        ours,
        theirs_far,
        MergeOptions {
            unit: MergeUnit::Block,
            ..MergeOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        combined.render_clean().unwrap(),
        "ONE\ntwo\n\nthree\nFOUR\n"
    );
}

#[test]
fn resolutions_are_explicit_and_counted() {
    let outcome = merge("a\nb\nc\n", "a\nO\nc\n", "a\nT\nc\n");
    assert_eq!(outcome.resolve(&[Resolution::Ours]).unwrap(), "a\nO\nc\n");
    assert_eq!(outcome.resolve(&[Resolution::Theirs]).unwrap(), "a\nT\nc\n");
    assert_eq!(outcome.resolve(&[Resolution::Base]).unwrap(), "a\nb\nc\n");
    assert_eq!(
        outcome
            .resolve(&[Resolution::Custom("both\n".to_owned())])
            .unwrap(),
        "a\nboth\nc\n"
    );
    assert_eq!(
        outcome.resolve(&[]),
        Err(MergeError::ResolutionCount {
            conflicts: 1,
            resolutions: 0
        })
    );
    assert_eq!(
        outcome.resolve(&[Resolution::Ours, Resolution::Theirs]),
        Err(MergeError::ResolutionCount {
            conflicts: 1,
            resolutions: 2
        })
    );
}

#[test]
fn markers_only_when_asked_and_labels_validated() {
    let outcome = merge("a\nb", "a\nO", "a\nT");
    assert_eq!(
        outcome.render_with_markers("mine", "yours").unwrap(),
        "a\n<<<<<<< mine\nO\n=======\nT\n>>>>>>> yours\n"
    );
    assert_eq!(
        outcome.render_with_markers("bad\nlabel", "yours"),
        Err(MergeError::InvalidLabel)
    );
    /* Marker-like content in the text is data, not structure. */
    let tricky = merge("<<<<<<< x\n", "<<<<<<< x\nours\n", "<<<<<<< x\ntheirs\n");
    assert_eq!(tricky.conflict_count(), 1);
    assert_eq!(
        tricky.resolve(&[Resolution::Ours]).unwrap(),
        "<<<<<<< x\nours\n"
    );
}

#[test]
fn merge_limits_reject_before_diffing() {
    let byte_limited = MergeOptions {
        max_input_bytes: 4,
        ..MergeOptions::default()
    };
    assert!(matches!(
        merge3("a\n", "longer\n", "a\n", byte_limited),
        Err(MergeError::TooLarge { input: "ours", .. })
    ));
    let unit_limited = MergeOptions {
        max_units: 2,
        ..MergeOptions::default()
    };
    assert!(matches!(
        merge3("a\nb\nc\n", "a\n", "a\n", unit_limited),
        Err(MergeError::TooLarge { input: "base", .. })
    ));
}

#[test]
fn merge_is_deterministic_and_symmetric() {
    let (base, ours, theirs) = ("a\nb\nc\nd\n", "A\nb\nO\nd\n", "a\nB\nT\nd\n");
    let first = merge(base, ours, theirs);
    assert_eq!(first, merge(base, ours, theirs));
    let swapped = merge(base, theirs, ours);
    assert_eq!(first.conflict_count(), swapped.conflict_count());
    for (one, two) in first.conflicts().zip(swapped.conflicts()) {
        assert_eq!(one.base, two.base);
        assert_eq!(one.ours, two.theirs);
        assert_eq!(one.theirs, two.ours);
    }
    assert_eq!(
        clean("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"),
        clean("a\nb\nc\n", "a\nb\nC\n", "A\nb\nc\n")
    );
}

/// Fixed-seed xorshift64: property sweeps without a fuzzing
/// dependency, reproducing exactly on failure.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound.max(1) as u64).unwrap()
    }
}

const LINE_POOL: [&str; 6] = ["alpha\n", "beta\n", "gamma\n", "\n", "x\n", "alpha\n"];

fn random_text(rng: &mut Rng) -> String {
    let lines = rng.below(9);
    (0..lines)
        .map(|_| LINE_POOL[rng.below(LINE_POOL.len())])
        .collect()
}

fn mutate(rng: &mut Rng, text: &str) -> String {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    for _ in 0..rng.below(4) {
        match rng.below(3) {
            0 if !lines.is_empty() => {
                lines.remove(rng.below(lines.len()));
            }
            1 => {
                let at = rng.below(lines.len() + 1);
                lines.insert(at, LINE_POOL[rng.below(LINE_POOL.len())]);
            }
            _ if !lines.is_empty() => {
                let at = rng.below(lines.len());
                lines[at] = LINE_POOL[rng.below(LINE_POOL.len())];
            }
            _ => {}
        }
    }
    lines.concat()
}

#[test]
fn merge_invariants_hold_over_random_mutations() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..2_000 {
        let base = random_text(&mut rng);
        let ours = mutate(&mut rng, &base);
        let theirs = mutate(&mut rng, &base);

        /* Identity laws. */
        if clean(&base, &ours, &base) != ours || clean(&base, &base, &theirs) != theirs {
            panic!("identity failed base={base:?} ours={ours:?} theirs={theirs:?} merged_ours={:?} merged_theirs={:?}",
                clean(&base, &ours, &base), clean(&base, &base, &theirs));
        }
        assert_eq!(clean(&base, &ours, &base), ours);
        assert_eq!(clean(&base, &base, &theirs), theirs);
        assert_eq!(clean(&base, &ours, &ours), ours);

        let outcome = merge(&base, &ours, &theirs);
        assert_eq!(outcome, merge(&base, &ours, &theirs), "determinism");
        assert_partition(&outcome, &base, MergeUnit::Line);

        /* Symmetry: same conflict count, swapped sides, and a
         * clean result is identical either way round. */
        let swapped = merge(&base, &theirs, &ours);
        assert_eq!(outcome.conflict_count(), swapped.conflict_count());
        if outcome.is_clean() {
            assert_eq!(outcome.render_clean(), swapped.render_clean());
        }

        /* Every conflict preserves both sides verbatim, and
         * resolving all conflicts one way is always possible. */
        let count = outcome.conflict_count();
        assert!(outcome.resolve(&vec![Resolution::Ours; count]).is_ok());
        assert!(outcome.resolve(&vec![Resolution::Theirs; count]).is_ok());
        for segment in outcome.segments() {
            if let MergeSegment::Conflict(conflict) = segment {
                assert_ne!(conflict.ours, conflict.theirs);
                assert_ne!(conflict.ours, conflict.base);
                assert_ne!(conflict.theirs, conflict.base);
            }
        }
    }
}

#[test]
fn hostile_merge_corpus_never_loses_text() {
    let corpus: [(&str, &str, &str); 10] = [
        ("", "", ""),
        ("\n\n\n", "\n", "\n\n\n\n"),
        ("a\0b\nc\n", "a\0B\nc\n", "a\0b\nC\n"),
        ("e\u{301}\n", "e\u{301}!\n", "e\u{301}?\n"),
        (
            "no newline at all",
            "no newline at all!",
            "no newline at all?",
        ),
        (
            "same\nsame\nsame\n",
            "same\nsame\n",
            "same\nsame\nsame\nsame\n",
        ),
        ("  \n\t\n", "  x\n\t\n", "  \n\ty\n"),
        ("a\r\nb\rc\n", "A\r\nb\rc\n", "a\r\nb\rc\n"),
        ("=======\n", "=======\nours\n", "=======\ntheirs\n"),
        ("x", "", "y"),
    ];
    for (base, ours, theirs) in corpus {
        for unit in [MergeUnit::Line, MergeUnit::Block] {
            let outcome = merge3(
                base,
                ours,
                theirs,
                MergeOptions {
                    unit,
                    ..MergeOptions::default()
                },
            )
            .unwrap();
            assert_partition(&outcome, base, unit);
            let count = outcome.conflict_count();
            let resolved_ours = outcome.resolve(&vec![Resolution::Ours; count]).unwrap();
            let resolved_theirs = outcome.resolve(&vec![Resolution::Theirs; count]).unwrap();
            if count == 0 {
                assert_eq!(resolved_ours, resolved_theirs);
            }
            /* Markers render without panicking on any of it. */
            assert!(outcome.render_with_markers("o", "t").is_ok());
        }
    }
    /* A large run of identical lines, edited at both ends. */
    let base = "same\n".repeat(5_000);
    let mut ours = base.clone();
    ours.replace_range(0..4, "head");
    let mut theirs = base.clone();
    let tail = theirs.len() - 5;
    theirs.replace_range(tail..tail + 4, "tail");
    let merged = clean(&base, &ours, &theirs);
    assert!(merged.starts_with("head\n"));
    assert!(merged.ends_with("tail\n"));
}

#[test]
fn content_hash_vectors_and_hex_round_trip() {
    assert_eq!(
        ContentHash::of_text("").to_string(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        ContentHash::of_text("abc").to_string(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let hash = ContentHash::of_text("palim");
    assert_eq!(ContentHash::from_hex(&hash.to_string()).unwrap(), hash);
    assert_eq!(
        ContentHash::from_hex(&hash.to_string().to_uppercase()).unwrap(),
        hash
    );
    for bad in ["", "abc", &"z".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
        assert!(matches!(
            ContentHash::from_hex(bad),
            Err(TransactionError::InvalidHash)
        ));
    }
    let table = PieceTable::from_text("palim");
    assert_eq!(ContentHash::of_table(&table), hash);
}

#[test]
fn verified_transaction_applies_as_one_undo_step() {
    let mut table = PieceTable::from_text("one two three");
    /* Deliberately unsorted: coordinates, not list order, rule. */
    let transaction = VerifiedTransaction::new(vec![
        VerifiedEdit::replace(8..13, "three", "3"),
        VerifiedEdit::replace(0..3, "one", "1"),
        VerifiedEdit::insert(7, "!"),
    ])
    .with_precondition(ContentHash::of_text("one two three"));
    let applied = transaction.apply(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "1 two! 3");
    assert_eq!(applied.edit_count(), 3);
    assert_eq!(applied.before(), ContentHash::of_text("one two three"));
    assert_eq!(applied.after(), ContentHash::of_text("1 two! 3"));
    assert_eq!(table.undo_depth(), 1);
    assert!(table.undo());
    assert_eq!(table.text().unwrap(), "one two three");
    assert!(table.redo());
    assert_eq!(table.text().unwrap(), "1 two! 3");
}

#[test]
fn failed_validation_changes_nothing_and_reports_everything() {
    let mut table = PieceTable::from_text("one two three");
    table.insert(13, "!").unwrap();
    let undo_depth = table.undo_depth();
    let transaction = VerifiedTransaction::new(vec![
        VerifiedEdit::replace(0..3, "ONE", "1"),
        VerifiedEdit::replace(4..7, "TWO", "2"),
        VerifiedEdit::replace(8..13, "three", "three"),
    ])
    .with_precondition(ContentHash::of_text("stale"));
    let error = transaction.apply(&mut table).unwrap_err();
    let TransactionError::Validation(failures) = error else {
        panic!("expected validation error, got {error:?}");
    };
    /* Precondition, two mismatches, and the no-op: all four. */
    assert_eq!(failures.len(), 4);
    assert!(matches!(
        failures[0].kind,
        FailureKind::PreconditionMismatch { .. }
    ));
    assert_eq!(table.text().unwrap(), "one two three!");
    assert_eq!(table.undo_depth(), undo_depth);
}

#[test]
fn overlap_rules_are_exact() {
    let table = PieceTable::from_text("0123456789");
    let overlapping: Vec<Vec<VerifiedEdit>> = vec![
        vec![
            VerifiedEdit::replace(0..4, "0123", "a"),
            VerifiedEdit::replace(3..6, "345", "b"),
        ],
        /* A long range swallowing a later edit, with an innocent
         * edit sorted between them. */
        vec![
            VerifiedEdit::replace(0..9, "012345678", "a"),
            VerifiedEdit::replace(1..2, "1", "b"),
            VerifiedEdit::replace(5..6, "5", "c"),
        ],
        vec![VerifiedEdit::insert(5, "a"), VerifiedEdit::insert(5, "b")],
        vec![
            VerifiedEdit::replace(2..8, "234567", "a"),
            VerifiedEdit::insert(5, "b"),
        ],
    ];
    for edits in overlapping {
        let error = VerifiedTransaction::new(edits)
            .validate(&table)
            .unwrap_err();
        let TransactionError::Validation(failures) = error else {
            panic!("expected validation error");
        };
        assert!(
            failures
                .iter()
                .any(|failure| matches!(failure.kind, FailureKind::Overlaps { .. })),
            "expected an overlap failure in {failures:?}"
        );
    }
    /* Adjacent ranges and boundary insertions are fine. */
    let mut table = PieceTable::from_text("0123456789");
    let transaction = VerifiedTransaction::new(vec![
        VerifiedEdit::replace(0..2, "01", "a"),
        VerifiedEdit::insert(2, "-"),
        VerifiedEdit::replace(2..4, "23", "b"),
        VerifiedEdit::insert(4, "-"),
        VerifiedEdit::replace(4..6, "45", "c"),
    ]);
    let applied = transaction.apply(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "a-b-c6789");
    applied.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "0123456789");
}

#[test]
fn malformed_edits_fail_with_specific_kinds() {
    let table = PieceTable::from_text("aé b");
    type KindCheck = fn(&FailureKind) -> bool;
    let cases: Vec<(VerifiedEdit, KindCheck)> = vec![
        (VerifiedEdit::replace(0..99, "x".repeat(99), "y"), |kind| {
            matches!(kind, FailureKind::OutOfRange { .. })
        }),
        (
            VerifiedEdit::replace(std::ops::Range { start: 3, end: 1 }, "", "y"),
            |kind| matches!(kind, FailureKind::OutOfRange { .. }),
        ),
        (VerifiedEdit::replace(0..2, "a", "y"), |kind| {
            matches!(kind, FailureKind::ExpectedLengthMismatch { .. })
        }),
        (
            /* Insertion inside the two-byte é. */
            VerifiedEdit::insert(2, "y"),
            |kind| matches!(kind, FailureKind::NotCharBoundary),
        ),
        (VerifiedEdit::replace(0..2, "aé", "y"), |kind| {
            matches!(kind, FailureKind::ExpectedLengthMismatch { .. })
        }),
    ];
    for (edit, expected_kind) in cases {
        let error = VerifiedTransaction::new(vec![edit])
            .validate(&table)
            .unwrap_err();
        let TransactionError::Validation(failures) = error else {
            panic!("expected validation error");
        };
        assert_eq!(failures.len(), 1);
        assert!(
            expected_kind(&failures[0].kind),
            "got {:?}",
            failures[0].kind
        );
    }
}

#[test]
fn transaction_limits_bound_the_proposal() {
    let table = PieceTable::from_text("abc");
    let mut transaction = VerifiedTransaction::new(vec![
        VerifiedEdit::insert(0, "x"),
        VerifiedEdit::insert(3, "y"),
    ]);
    transaction.limits = TransactionLimits {
        max_edits: 1,
        ..TransactionLimits::default()
    };
    let error = transaction.validate(&table).unwrap_err();
    let TransactionError::Validation(failures) = error else {
        panic!("expected validation error");
    };
    assert!(matches!(failures[0].kind, FailureKind::TooLarge { .. }));
    transaction.limits = TransactionLimits {
        max_replacement_bytes: 1,
        ..TransactionLimits::default()
    };
    assert!(transaction.validate(&table).is_err());
}

#[test]
fn rollback_is_verified_against_later_edits() {
    let mut table = PieceTable::from_text("hello world");
    let applied = VerifiedTransaction::whole_document("hello world", "hello palim")
        .apply(&mut table)
        .unwrap();
    assert_eq!(table.text().unwrap(), "hello palim");
    /* A later edit moves the document on: rollback must refuse
     * rather than overwrite it. */
    table.insert(11, "!").unwrap();
    assert!(applied.rollback(&mut table).is_err());
    assert_eq!(table.text().unwrap(), "hello palim!");
    /* Undo the later edit and rollback works, as its own step. */
    assert!(table.undo());
    let rolled_back = applied.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "hello world");
    assert_eq!(rolled_back.after(), applied.before());
}

#[test]
fn whole_document_guard_rejects_a_moved_document() {
    let mut table = PieceTable::from_text("newer text");
    let error = VerifiedTransaction::whole_document("older text", "merged")
        .apply(&mut table)
        .unwrap_err();
    assert!(matches!(error, TransactionError::Validation(_)));
    assert_eq!(table.text().unwrap(), "newer text");
    assert!(!table.can_undo());
}

#[test]
fn empty_transaction_is_a_verified_no_op() {
    let mut table = PieceTable::from_text("abc");
    let applied = VerifiedTransaction::new(vec![])
        .with_precondition(ContentHash::of_text("abc"))
        .apply(&mut table)
        .unwrap();
    assert_eq!(applied.before(), applied.after());
    assert!(!table.can_undo());
    applied.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "abc");
}

fn temp_document(_name: &str) -> (tempfile::TempDir, PathBuf) {
    let guard = tempfile::tempdir().unwrap();
    let directory = guard.path().to_path_buf();
    (guard, directory.join("note.txt"))
}

#[test]
fn document_apply_verified_is_journaled_and_rejected_ones_are_not() {
    let (_temp_guard_117, path) = temp_document("journaled");
    fs::write(&path, "one two").unwrap();
    {
        let mut document = Document::open(&path).unwrap();
        let rejected = VerifiedTransaction::new(vec![VerifiedEdit::replace(0..3, "ONE", "1")]);
        assert!(document.apply_verified(&rejected).is_err());
        let accepted = VerifiedTransaction::new(vec![
            VerifiedEdit::replace(0..3, "one", "1"),
            VerifiedEdit::replace(4..7, "two", "2"),
        ]);
        document.apply_verified(&accepted).unwrap();
        // Dropped without saving.
    }
    let mut document = Document::open(&path).unwrap();
    /* Exactly one journaled transaction: the accepted one. */
    assert_eq!(document.recovery().transactions, 1);
    assert_eq!(document.table().text().unwrap(), "1 2");
    assert!(document.undo().unwrap());
    assert_eq!(document.table().text().unwrap(), "one two");
}

#[test]
fn multi_document_transaction_validates_all_before_applying_any() {
    let (_temp_guard_118, first_path) = temp_document("multi-first");
    let (_temp_guard_119, second_path) = temp_document("multi-second");
    fs::write(&first_path, "alpha").unwrap();
    fs::write(&second_path, "beta").unwrap();
    let mut first = Document::open(&first_path).unwrap();
    let mut second = Document::open(&second_path).unwrap();

    let bad = MultiDocumentTransaction::new(vec![
        DocumentPlan {
            id: "first".to_owned(),
            transaction: VerifiedTransaction::whole_document("alpha", "ALPHA"),
        },
        DocumentPlan {
            id: "second".to_owned(),
            transaction: VerifiedTransaction::whole_document("stale", "BETA"),
        },
    ]);
    let error = bad
        .apply(&mut [("first", &mut first), ("second", &mut second)])
        .unwrap_err();
    let TransactionError::MultiValidation(failures) = error else {
        panic!("expected multi validation error, got {error:?}");
    };
    assert!(failures.iter().all(|failure| failure.id == "second"));
    assert_eq!(first.table().text().unwrap(), "alpha");
    assert_eq!(second.table().text().unwrap(), "beta");
    assert!(!first.is_dirty() && !second.is_dirty());

    let good = MultiDocumentTransaction::new(vec![
        DocumentPlan {
            id: "first".to_owned(),
            transaction: VerifiedTransaction::whole_document("alpha", "ALPHA"),
        },
        DocumentPlan {
            id: "second".to_owned(),
            transaction: VerifiedTransaction::whole_document("beta", "BETA"),
        },
    ]);
    let applied = good
        .apply(&mut [("first", &mut first), ("second", &mut second)])
        .unwrap();
    assert_eq!(applied.len(), 2);
    assert_eq!(first.table().text().unwrap(), "ALPHA");
    assert_eq!(second.table().text().unwrap(), "BETA");
    /* Each document rolls back through its own verified inverse. */
    first.rollback_verified(&applied[0].applied).unwrap();
    second.rollback_verified(&applied[1].applied).unwrap();
    assert_eq!(first.table().text().unwrap(), "alpha");
    assert_eq!(second.table().text().unwrap(), "beta");
}

#[test]
fn multi_document_plan_shape_errors() {
    let (_temp_guard_120, path) = temp_document("multi-shape");
    fs::write(&path, "alpha").unwrap();
    let mut document = Document::open(&path).unwrap();
    let plan = |id: &str| DocumentPlan {
        id: id.to_owned(),
        transaction: VerifiedTransaction::whole_document("alpha", "ALPHA"),
    };
    let duplicate = MultiDocumentTransaction::new(vec![plan("a"), plan("a")]);
    assert!(matches!(
        duplicate.apply(&mut [("a", &mut document)]),
        Err(TransactionError::DuplicateDocument(_))
    ));
    let missing = MultiDocumentTransaction::new(vec![plan("ghost")]);
    assert!(matches!(
        missing.apply(&mut [("a", &mut document)]),
        Err(TransactionError::MissingDocument(_))
    ));
    let (_temp_guard_121, other_path) = temp_document("multi-shape-other");
    fs::write(&other_path, "alpha").unwrap();
    let mut other = Document::open(&other_path).unwrap();
    let single = MultiDocumentTransaction::new(vec![plan("a")]);
    assert!(matches!(
        single.apply(&mut [("a", &mut document), ("a", &mut other)]),
        Err(TransactionError::DuplicateDocument(_))
    ));
    assert_eq!(document.table().text().unwrap(), "alpha");
}

#[test]
fn merge_resolution_applies_as_a_verified_transaction() {
    /* The intended composition: merge, resolve explicitly, then
     * apply guarded by the hash of the text that was merged into,
     * so a document that moved in between is never overwritten. */
    let mut table = PieceTable::from_text("a\nOURS\nc\n");
    let outcome = merge("a\nb\nc\n", "a\nOURS\nc\n", "a\nTHEIRS\nc\n");
    let resolved = outcome.resolve(&[Resolution::Theirs]).unwrap();
    let applied = VerifiedTransaction::whole_document("a\nOURS\nc\n", resolved)
        .apply(&mut table)
        .unwrap();
    assert_eq!(table.text().unwrap(), "a\nTHEIRS\nc\n");
    applied.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "a\nOURS\nc\n");
}

#[test]
fn random_transactions_apply_and_roll_back_exactly() {
    let mut rng = Rng(0x1234_5678_9abc_def0);
    for _ in 0..500 {
        /* Build a document of distinct words and a set of
         * non-overlapping replacements over it. */
        let words: Vec<String> = (0..12).map(|index| format!("w{index}")).collect();
        let text = words.join(" ");
        let mut edits = Vec::new();
        let mut offset = 0;
        for word in &words {
            if rng.below(2) == 0 {
                edits.push(VerifiedEdit::replace(
                    offset..offset + word.len(),
                    word.clone(),
                    format!("X{}", rng.below(100)),
                ));
            }
            offset += word.len() + 1;
        }
        let mut table = PieceTable::from_text(&text);
        let transaction =
            VerifiedTransaction::new(edits).with_precondition(ContentHash::of_text(&text));
        let applied = transaction.apply(&mut table).unwrap();
        assert_eq!(applied.after(), ContentHash::of_table(&table));
        applied.rollback(&mut table).unwrap();
        assert_eq!(table.text().unwrap(), text);

        /* Corrupting one expected text rejects the whole thing. */
        if !transaction.edits.is_empty() {
            let mut corrupted = transaction.clone();
            corrupted.edits[0].expected = "corrupted".to_owned();
            corrupted.edits[0].range =
                corrupted.edits[0].range.start..corrupted.edits[0].range.start + 9;
            let mut table = PieceTable::from_text(&text);
            assert!(corrupted.apply(&mut table).is_err());
            assert_eq!(table.text().unwrap(), text);
            assert!(!table.can_undo());
        }
    }
}

#[test]
fn repeated_lines_identity() {
    let base = "alpha\nbeta\nalpha\nbeta\nx\n";
    let ours = "alpha\nbeta\nbeta\nbeta\nalpha\nx\n";
    assert_eq!(clean(base, ours, base), ours);
}

#[test]
fn insertion_inside_the_other_sides_replacement_conflicts() {
    let outcome = merge("a\nb\nc\nd\n", "a\nb\nnew\nc\nd\n", "a\nB\nC\nd\n");
    assert_eq!(outcome.conflict_count(), 1);
    let conflict = outcome.conflicts().next().unwrap();
    assert_eq!(conflict.base, "b\nc\n");
    assert_eq!(conflict.ours, "b\nnew\nc\n");
    assert_eq!(conflict.theirs, "B\nC\n");
}

#[test]
fn zero_diff_deadline_still_preserves_everything() {
    let options = MergeOptions {
        diff_deadline: std::time::Duration::ZERO,
        ..MergeOptions::default()
    };
    let base = "a\nb\nc\n";
    let outcome = merge3(base, "A\nb\nc\n", "a\nb\nC\n", options).unwrap();
    assert_partition(&outcome, base, MergeUnit::Line);
    let count = outcome.conflict_count();
    assert!(outcome.resolve(&vec![Resolution::Ours; count]).is_ok());
    assert!(outcome.resolve(&vec![Resolution::Theirs; count]).is_ok());
}
