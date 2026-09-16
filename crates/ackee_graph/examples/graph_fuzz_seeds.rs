//! Writes the fuzz targets' seed inputs as corpora for the libFuzzer targets:
//! `cargo run -p ackee_graph --example graph_fuzz_seeds -- crates/ackee_graph/fuzz/corpus`.

use std::path::PathBuf;

use ackee_graph::fuzzing::{Fixture, Target, seeds};

fn main() -> std::io::Result<()> {
    let root = std::env::args_os().nth(1).map_or_else(
        || PathBuf::from("crates/ackee_graph/fuzz/corpus"),
        PathBuf::from,
    );
    let fixture = Fixture::new();
    for target in Target::ALL {
        let dir = root.join(target.name());
        std::fs::create_dir_all(&dir)?;
        for (i, seed) in seeds(&fixture, target).iter().enumerate() {
            std::fs::write(dir.join(format!("seed-{i}")), seed)?;
        }
    }
    println!("seeds written to {}", root.display());
    Ok(())
}
