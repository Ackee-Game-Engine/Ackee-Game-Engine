//! Writes the book's Limits page from the engine's table of limits:
//! `cargo run -p ackee_engine --example limits_reference`.
//!
//! `crates/ackee_engine/tests/limits.rs` checks that the file on disk is what this would write,
//! so the page cannot say a number the engine does not enforce.

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(ackee_engine::limits::book_page_path, PathBuf::from);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, ackee_engine::limits::book_page())?;
    println!("wrote {}", path.display());
    Ok(())
}
