//! Example: explicit write session with an explicit
//! transaction. Read-only browsing stays in `browse.rs`;
//! this type is the opt-in that can modify the file.
//!
//! Run with: `cargo run -p palim-db --example write`

use palim_db::{Param, Writable};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = std::env::temp_dir().join("palim-db-example");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("notes.db");
    let _ = std::fs::remove_file(&path);
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);")?;
    }

    let mut session = Writable::open(&path)?;
    session.begin()?;
    let outcome = session.execute(
        "INSERT INTO notes (body) VALUES (?1)",
        &[Param::Text {
            value: "written explicitly".to_owned(),
        }],
    )?;
    println!("inserted row {}", outcome.last_insert_rowid);
    session.commit()?;
    println!("rows: {}", session.table_page("notes", 0, 10)?.rows.len());
    Ok(())
}
