//! Writes the fuzz targets' seed inputs as corpora for the libFuzzer targets:
//! `cargo run -p ackee_mcp --example mcp_fuzz_seeds -- crates/ackee_mcp/fuzz/corpus`.

use std::path::PathBuf;

use ackee_mcp::fuzzing::{Target, seeds};

fn main() -> std::io::Result<()> {
    let root = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from("crates/ackee_mcp/fuzz/corpus"),
        PathBuf::from,
    );
    for target in Target::ALL {
        let dir = root.join(target.name());
        std::fs::create_dir_all(&dir)?;
        for (index, seed) in seeds(target).iter().enumerate() {
            std::fs::write(dir.join(format!("seed-{index}")), seed)?;
        }
    }
    println!("seeds written to {}", root.display());
    Ok(())
}
