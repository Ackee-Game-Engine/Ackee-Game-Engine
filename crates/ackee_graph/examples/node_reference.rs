//! Writes the book's list of every built-in graph node from the registry:
//! `cargo run -p ackee_graph --example node_reference`.
//!
//! A unit test in `registry/reference.rs` checks that the file on disk is what this would
//! write, so the book cannot leave out a node graphs have.

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(ackee_graph::registry::node_reference_path, PathBuf::from);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let reference = ackee_graph::registry::node_reference().map_err(std::io::Error::other)?;
    std::fs::write(&path, reference)?;
    println!("wrote {}", path.display());
    Ok(())
}
