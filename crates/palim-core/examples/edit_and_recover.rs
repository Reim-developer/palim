//! Example: edit a document, drop it without saving, and recover the
//! unsaved state from the journal on reopen.
//!
//! Run with: `cargo run -p palim-core --example edit_and_recover`

use std::fs;

use palim_core::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = std::env::temp_dir().join("palim-example");
    fs::create_dir_all(&directory)?;
    let path = directory.join("note.txt");
    fs::write(&path, "hello")?;
    let _ = fs::remove_file(Document::journal_path_for(&path));

    {
        let mut document = Document::open(&path)?;
        document.insert(5, " world")?;
        println!("edited, dirty: {}", document.is_dirty());
        // Dropped without save(), as if the process had crashed.
    }

    let mut document = Document::open(&path)?;
    println!(
        "recovered {} transaction(s), torn tail: {}",
        document.recovery().transactions,
        document.recovery().torn_tail
    );
    println!("text: {}", document.table().text()?);
    document.save()?;
    println!("saved: {}", fs::read_to_string(&path)?);
    Ok(())
}
