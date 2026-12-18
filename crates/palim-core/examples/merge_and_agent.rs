//! Example: merge two edits of one text, resolve the conflict
//! explicitly, and apply the result as a verified agent
//! transaction that can be rolled back.
//!
//! Run with: `cargo run -p palim-core --example merge_and_agent`

use palim_core::{merge3, MergeOptions, PieceTable, Resolution, VerifiedEdit, VerifiedTransaction};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let base = "title\nbody\nfooter\n";
    let ours = "title\nbody, expanded\nfooter\n";
    let theirs = "TITLE\nbody, rewritten\nfooter\n";

    let outcome = merge3(base, ours, theirs, MergeOptions::default())?;
    println!(
        "clean: {}, conflicts: {}",
        outcome.is_clean(),
        outcome.conflict_count()
    );
    for conflict in outcome.conflicts() {
        println!(
            "conflict over base {:?}: ours {:?} vs theirs {:?}",
            conflict.base, conflict.ours, conflict.theirs
        );
    }
    let resolved = outcome.resolve(&[Resolution::Theirs])?;
    println!("resolved:\n{resolved}");

    /* Apply the resolution guarded by the text currently in the
     * document: if it had moved since the merge, this would fail
     * validation instead of overwriting the newer text. */
    let mut table = PieceTable::from_text(ours);
    let applied = VerifiedTransaction::whole_document(ours, resolved).apply(&mut table)?;
    println!("applied, hash now {}", applied.after());

    /* A second, smaller verified edit, then a verified rollback. */
    let edit = VerifiedTransaction::new(vec![VerifiedEdit::replace(0..5, "TITLE", "Title")]);
    let applied_edit = edit.apply(&mut table)?;
    println!("after edit:\n{}", table.text()?);
    applied_edit.rollback(&mut table)?;
    println!("after rollback:\n{}", table.text()?);
    Ok(())
}
