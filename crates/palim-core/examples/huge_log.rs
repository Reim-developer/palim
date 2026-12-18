//! Example: generate a deterministic log file and measure opening,
//! line windows, search, filtering, tail appends, and resident
//! memory (VmRSS/VmHWM on Linux).
//!
//! Run with:
//! `cargo run --release -p palim-core --example huge_log -- 256`
//! The argument is the approximate size in MiB. The generated file
//! is left in the system temporary directory and its path printed.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::time::Instant;

use palim_core::Document;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mib: usize = env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(64);
    let target = mib * 1024 * 1024;
    let path = env::temp_dir().join("palim-huge-log.log");
    let started = Instant::now();
    let mut file = std::io::BufWriter::new(fs::File::create(&path)?);
    let mut written = 0_usize;
    let mut line = 0_usize;
    while written < target {
        let level = if line.is_multiple_of(997) {
            "ERROR"     
        } else {    
            "INFO" 
        };
        let text = format!(
            "2026-12-18T02:00:{:02}.{:03}Z {level} worker={} request={line} \
             path=/api/items/{} status=200 latency_ms={}\n",
            line % 60,
            line % 1000,
            line % 32,
            line % 10_000,
            line % 251,
        );
        file.write_all(text.as_bytes())?;
        written += text.len();
        line += 1;
    }
    file.flush()?;
    drop(file);
    let _ = fs::remove_file(Document::journal_path_for(&path));
    println!(
        "generated {} bytes, {line} lines in {:?}: {}",
        written,
        started.elapsed(),
        path.display()
    );

    let started = Instant::now();
    let mut document = Document::open(&path)?;
    println!("open: {:?}", started.elapsed());

    let started = Instant::now();
    let lines = document.table().line_count();
    println!("line_count ({lines}): {:?}", started.elapsed());

    let started = Instant::now();
    let mut bytes = 0_usize;
    for index in 0..200_usize {
        let at = (index * 9_973) % lines.saturating_sub(50).max(1);
        for text in document.table().lines_text(at, 50)? {
            bytes += text.len();
        }
    }
    println!(
        "200 random 50-line windows ({bytes} bytes): {:?}",
        started.elapsed()
    );

    let started = Instant::now();
    let found = document.table().find_all("ERROR");
    println!("find ERROR ({}): {:?}", found.len(), started.elapsed());

    let started = Instant::now();
    let matching = document.table().matching_lines("ERROR");
    println!(
        "filter ERROR ({} lines): {:?}",
        matching.len(),
        started.elapsed()
    );

    let mut append = OpenOptions::new().append(true).open(&path)?;
    for index in 0..10_000 {
        writeln!(append, "2026-12-18T02:01:00Z INFO tail line {index}")?;
    }
    append.flush()?;
    drop(append);
    let started = Instant::now();
    let poll = document.poll_external_append()?;
    println!("tail poll {poll:?}: {:?}", started.elapsed());
    println!("lines after tail: {}", document.table().line_count());
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if line.starts_with("VmRSS") || line.starts_with("VmHWM") {
                println!("{line}");
            }
        }
    }
    Ok(())
}
