//! Writes the book's engine node reference from the description table:
//! `cargo run -p ackee_script_host --example graph_nodes_reference`.
//!
//! A unit test in `natives.rs` checks that the file on disk is what this would write, so the
//! book cannot leave out a node graphs have.

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(ackee_script_host::graph_nodes_reference_path, PathBuf::from);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, ackee_script_host::graph_nodes_reference())?;
    println!("wrote {}", path.display());
    Ok(())
}
