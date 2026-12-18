//! Regression 006: a transaction whose expected and replacement
//! limits are asymmetric (insert far more than was expected, or
//! delete far more than is inserted) applied fine but could not
//! roll back, because the inverse kept the forward limits while
//! swapping the texts. The inverse must swap the limits too.

use palim_core::{PieceTable, TransactionLimits, VerifiedEdit, VerifiedTransaction};

#[test]
fn insert_heavy_transaction_rolls_back_under_asymmetric_limits() {
    let mut table = PieceTable::from_text("x");
    let mut transaction = VerifiedTransaction::new(vec![VerifiedEdit::insert(1, "y".repeat(100))]);
    transaction.limits = TransactionLimits {
        max_edits: 10,
        max_replacement_bytes: 100,
        max_expected_bytes: 0,
    };
    let applied = transaction.apply(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), format!("x{}", "y".repeat(100)));
    /* The inverse expects the 100 inserted bytes and replaces
     * them with nothing, so its limits are the forward limits
     * swapped. */
    assert_eq!(
        applied.inverse().limits,
        TransactionLimits {
            max_edits: 10,
            max_replacement_bytes: 0,
            max_expected_bytes: 100,
        }
    );
    let rolled_back = applied.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "x");
    /* Rolling back the rollback swaps the limits back. */
    assert_eq!(rolled_back.inverse().limits, transaction.limits);
    rolled_back.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), format!("x{}", "y".repeat(100)));
}

#[test]
fn delete_heavy_transaction_rolls_back_under_asymmetric_limits() {
    let original = "y".repeat(100);
    let mut table = PieceTable::from_text(&original);
    let mut transaction =
        VerifiedTransaction::new(vec![VerifiedEdit::replace(0..100, original.clone(), "")]);
    transaction.limits = TransactionLimits {
        max_edits: 10,
        max_replacement_bytes: 0,
        max_expected_bytes: 100,
    };
    let applied = transaction.apply(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), "");
    assert_eq!(
        applied.inverse().limits,
        TransactionLimits {
            max_edits: 10,
            max_replacement_bytes: 100,
            max_expected_bytes: 0,
        }
    );
    applied.rollback(&mut table).unwrap();
    assert_eq!(table.text().unwrap(), original);
}
