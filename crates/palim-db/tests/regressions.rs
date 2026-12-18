//! Aggregated regression tests, one file per case under
//! `tests/regressions/`.

#[path = "regressions/001_PageByteBudget.rs"]
mod page_byte_budget;

#[path = "regressions/002_PragmaSetterForm.rs"]
mod pragma_setter_form;

#[path = "regressions/003_BomTransactionControl.rs"]
mod bom_transaction_control;

#[path = "regressions/004_QuotedStatefulFunctions.rs"]
mod quoted_stateful_functions;

#[path = "regressions/005_LineCommentCarriageReturn.rs"]
mod line_comment_carriage_return;

#[path = "regressions/006_OversizedSqlCapBeforeTokenize.rs"]
mod oversized_sql_cap_before_tokenize;

#[path = "regressions/007_SubMillisecondBudget.rs"]
mod sub_millisecond_budget;

#[path = "regressions/008_WideRowMaterialization.rs"]
mod wide_row_materialization;
