//! Regression 010: a merge diff that exceeded its deadline
//! silently degraded to a coarser replacement (at the top
//! level, a whole-document conflict), so the outcome depended
//! on machine speed and a two-second review deadline could
//! turn disjoint edits into one giant conflict. Deadline
//! expiry and excess estimated work are now explicit errors,
//! a middle sharing no unit with the base is replaced exactly
//! without diffing, and block splitting no longer builds a
//! slice per line inside a handful of blocks.

use std::time::Duration;

use palim_core::{merge3, MergeError, MergeOptions, MergeUnit, Resolution};

fn lines(prefix: &str, count: usize) -> String {
    (0..count)
        .map(|index| format!("{prefix}{index}\n"))
        .collect()
}

#[test]
fn deadline_expiry_is_an_explicit_error_not_a_widened_conflict() {
    let options = MergeOptions {
        diff_deadline: Duration::ZERO,
        ..MergeOptions::default()
    };
    /* The middle shares units with the base, so a real diff
     * is needed and the zero deadline cannot be met. */
    assert_eq!(
        merge3("a\nb\nc\n", "b\na\nc\n", "a\nb\nc\n", options),
        Err(MergeError::DiffDeadlineExceeded)
    );
    /* Identical inputs need no diff and still merge. */
    let outcome = merge3("a\nb\n", "a\nb\n", "a\nb\n", options).unwrap();
    assert_eq!(outcome.render_clean().unwrap(), "a\nb\n");
}

#[test]
fn disjoint_rewrite_is_exact_without_diff_work() {
    let base = lines("line", 100);
    let ours = lines("ours", 100);
    let options = MergeOptions {
        max_diff_work: 0,
        diff_deadline: Duration::ZERO,
        ..MergeOptions::default()
    };
    /* No shared unit: the exact change is one replacement,
     * however large, and consumes no diff work. */
    let outcome = merge3(&base, &ours, &base, options).unwrap();
    assert_eq!(outcome.render_clean().unwrap(), ours);
    /* Both sides rewriting disjointly is one exact conflict
     * carrying all three texts, not a diff artefact. */
    let theirs = lines("theirs", 100);
    let outcome = merge3(&base, &ours, &theirs, options).unwrap();
    assert_eq!(outcome.conflict_count(), 1);
    assert_eq!(outcome.resolve(&[Resolution::Theirs]).unwrap(), theirs);
}

#[test]
fn excess_estimated_work_is_rejected_before_diffing() {
    let base = lines("line", 100);
    let ours: String = (0..100)
        .map(|index| {
            if index % 2 == 0 {
                format!("new{index}\n")
            } else {
                format!("line{index}\n")
            }
        })
        .collect();
    let options = MergeOptions {
        max_diff_work: 10,
        ..MergeOptions::default()
    };
    assert!(matches!(
        merge3(&base, &ours, &base, options),
        Err(MergeError::DiffTooComplex {
            input: "ours",
            estimated_work,
            max_diff_work: 10,
        }) if estimated_work > 10
    ));
    /* The same merge fits a sufficient bound. */
    let outcome = merge3(&base, &ours, &base, MergeOptions::default()).unwrap();
    assert_eq!(outcome.render_clean().unwrap(), ours);
}

#[test]
fn block_merge_with_many_lines_in_one_block() {
    /* Fifty thousand lines, one block: the unit bound counts
     * the block, and splitting must not build a line vector
     * the bound never authorized. Both edits land in the one
     * block, so they conflict as one unit. */
    let base = format!("{}\n", "x\n".repeat(50_000));
    let ours = format!("y\n{}\n", "x\n".repeat(49_999));
    let theirs = format!("{}z\n\n", "x\n".repeat(49_999));
    let options = MergeOptions {
        unit: MergeUnit::Block,
        max_units: 2,
        max_input_bytes: 1024 * 1024,
        ..MergeOptions::default()
    };
    let outcome = merge3(&base, &ours, &theirs, options).unwrap();
    assert_eq!(outcome.conflict_count(), 1);
    let conflict = outcome.conflicts().next().unwrap();
    assert_eq!(conflict.base_units, 0..1);
    assert_eq!(conflict.base, base);
    assert_eq!(outcome.resolve(&[Resolution::Ours]).unwrap(), ours);
}
