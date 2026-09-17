//! Writes the book's tool reference from the description table:
//! `cargo run -p ackee_mcp --example mcp_reference`.
//!
//! `crates/ackee_mcp/tests/reference.rs` checks that the file on disk is what this would
//! write, so the book cannot drift from what `tools/list` says.

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(ackee_mcp::book_reference_path, PathBuf::from);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, ackee_mcp::book_reference())?;
    println!("wrote {}", path.display());
    Ok(())
}
