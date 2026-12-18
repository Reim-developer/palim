//! Regression 008: `merge3` split every input into its unit
//! vector before checking the byte and unit limits, so the
//! allocation the limits exist to bound happened before an
//! oversized input was rejected (millions of tiny lines meant
//! a unit vector many times the input size). Limits are now
//! checked by allocation-free counting first; these cases pin
//! the observable contract of that check: exact counts in the
//! error, for both units, and first-offender order.

use palim_core::{merge3, MergeError, MergeOptions, MergeUnit};

#[test]
fn byte_oversized_input_reports_exact_unit_count() {
    let base = "a\n".repeat(1_000);
    let options = MergeOptions {
        max_input_bytes: 10,
        ..MergeOptions::default()
    };
    assert_eq!(
        merge3(&base, "a\n", "a\n", options),
        Err(MergeError::TooLarge {
            input: "base",
            bytes: 2_000,
            units: 1_000,
        })
    );
}

#[test]
fn unit_oversized_block_input_reports_exact_block_count() {
    let options = MergeOptions {
        unit: MergeUnit::Block,
        max_units: 1,
        ..MergeOptions::default()
    };
    assert_eq!(
        merge3("one\ntwo\n\nthree\n\n", "x\n", "x\n", options),
        Err(MergeError::TooLarge {
            input: "base",
            bytes: 16,
            units: 2,
        })
    );
}

#[test]
fn first_offender_wins_in_base_ours_theirs_order() {
    /* Base is unit-oversized and ours is byte-oversized: the
     * base error is reported, as before the counting change. */
    let options = MergeOptions {
        max_input_bytes: 4,
        max_units: 2,
        ..MergeOptions::default()
    };
    assert!(matches!(
        merge3("a\nb\nc\n", "longer\n", "a\n", options),
        Err(MergeError::TooLarge { input: "base", .. })
    ));
    assert!(matches!(
        merge3("a\n", "longer\n", "even longer\n", options),
        Err(MergeError::TooLarge { input: "ours", .. })
    ));
}

#[test]
fn inputs_exactly_at_the_limits_still_merge() {
    let options = MergeOptions {
        max_input_bytes: 4,
        max_units: 2,
        ..MergeOptions::default()
    };
    let outcome = merge3("a\nb\n", "A\nb\n", "a\nB\n", options).unwrap();
    assert_eq!(outcome.render_clean().unwrap(), "A\nB\n");
}
