//! Aggregated regression tests, one file per case under
//! `tests/regressions/`.

#[path = "regressions/001_PageByteBudget.rs"]
mod page_byte_budget;

#[path = "regressions/002_PragmaSetterForm.rs"]
mod pragma_setter_form;

#[path = "regressions/003_BomTransactionControl.rs"]
mod bom_transaction_control;
