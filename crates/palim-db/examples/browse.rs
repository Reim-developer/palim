//! Example: create a small database, then browse it read-only
//! one page at a time.
//!
//! Run with: `cargo run -p palim-db --example browse`

use palim_db::Viewer;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = std::env::temp_dir().join("palim-db-example");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("notes.db");
    let _ = std::fs::remove_file(&path);
    {
        let connection = rusqlite::Connection::open(&path)?;
        connection.execute_batch(
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);
             INSERT INTO notes VALUES (1, 'first'), (2, 'second'), (3, 'third');",
        )?;
    }

    let viewer = Viewer::open(&path)?;
    for table in viewer.schema()?.tables {
        println!("table {}", table.name);
        let page = viewer.table_page(&table.name, 0, 2)?;
        for row in &page.rows {
            println!("  {row:?}");
        }
        println!("  more rows: {}", page.has_more);
    }
    Ok(())
}
