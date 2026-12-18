//! Regression 007: the `Display` rendering of an
//! `ExpectedMismatch` failure embedded the whole actual text
//! (up to the 16 MiB expected-text limit, debug-escaped), so a
//! single validation error could produce a multi-megabyte
//! message. Display shows a bounded preview and the true
//! length; the failure field keeps the full text.

use palim_core::{FailureKind, PieceTable, TransactionError, VerifiedEdit, VerifiedTransaction};

#[test]
fn mismatch_display_is_capped_but_the_field_is_not() {
    let actual = "a".repeat(100_000);
    let table = PieceTable::from_text(&actual);
    let transaction = VerifiedTransaction::new(vec![VerifiedEdit::replace(
        0..actual.len(),
        "b".repeat(actual.len()),
        "replacement",
    )]);
    let error = transaction.validate(&table).unwrap_err();
    let rendered = error.to_string();
    assert!(
        rendered.len() < 300,
        "display must stay bounded, got {} bytes",
        rendered.len()
    );
    assert!(
        rendered.contains("(first 80 of 100000 bytes)"),
        "display must state the true length: {rendered}"
    );
    /* The structured failure still carries every byte. */
    let TransactionError::Validation(failures) = error else {
        panic!("expected validation error");
    };
    assert_eq!(failures.len(), 1);
    let FailureKind::ExpectedMismatch { actual: carried } = &failures[0].kind else {
        panic!(
            "expected an expected-mismatch failure, got {:?}",
            failures[0].kind
        );
    };
    assert_eq!(carried, &actual);
}

#[test]
fn short_mismatch_display_is_unchanged_and_multibyte_preview_is_safe() {
    let short = FailureKind::ExpectedMismatch {
        actual: "hello".to_owned(),
    };
    assert_eq!(
        short.to_string(),
        "expected text does not match document text \"hello\""
    );
    /* A preview cut must not split a character: 100 two-byte
     * characters, cut at an 80-byte preview, is exact, and a
     * three-byte character straddling the cut backs off. */
    let even = FailureKind::ExpectedMismatch {
        actual: "\u{00e9}".repeat(100),
    };
    assert!(even.to_string().contains("(first 80 of 200 bytes)"));
    let straddling = FailureKind::ExpectedMismatch {
        actual: format!("{}x", "\u{20ac}".repeat(40)),
    };
    assert!(straddling.to_string().contains("(first 78 of 121 bytes)"));
}
