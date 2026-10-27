//! Writes the Python package's typed wrappers from the description table:
//! `cargo run -p ackee_mcp --example mcp_python`.
//!
//! `crates/ackee_mcp/tests/python_bindings.rs` checks that `tools/python/ackee/_tools.py` is
//! what this would write, so the wrappers cannot drift from what `tools/list` says.

use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .map_or_else(ackee_mcp::python::bindings_path, PathBuf::from);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, ackee_mcp::python::engine_bindings())?;
    println!("wrote {}", path.display());
    Ok(())
}
