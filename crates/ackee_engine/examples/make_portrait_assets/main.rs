//! Generates the portrait sample's assets in `samples/portrait_assets`: the character Ada,
//! baked out of the creator's pack, her animation graph, the facial performance she plays, and
//! the sloped lawn she strolls onto.
//!
//! Everything here is built by this repository's own code out of arithmetic — the base human,
//! the skin, the eyes, the dress, the hair, the clips, the performance and the ground — so
//! nothing in `samples/portrait_assets` was downloaded, scanned or bought, and running this
//! again on any machine writes the same bytes. `samples/portrait_assets/LICENSES.md` says so
//! file by file.
//!
//! The scene itself (`level.ron`), the input map and the replay are written by hand and
//! committed beside what this writes, the way every other sample's are.
//!
//! cargo run --release -p ackee_engine --example make_portrait_assets

mod character;
mod clips;
mod face;
mod graph;
mod skirt;
mod terrain;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// How large `samples/portrait_assets` may be. It is committed, so it has to stay small: Ada
/// with a 2K painted body skin and a 2K sheet of her own for her head is most of it, the lawn's
/// one tile is another three quarters of a megabyte, and the rest is text.
const BUDGET: usize = 30 * 1024 * 1024;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/portrait_assets");
    let started = Instant::now();

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files.extend(character::build(&started));
    files.insert(graph::FILE.to_owned(), graph::build().into_bytes());
    files.insert(face::FILE.to_owned(), face::build().into_bytes());
    files.extend(terrain::build());

    let mut total = 0;
    for (name, bytes) in &files {
        let path = root.join(name);
        write(&path, bytes);
        total += bytes.len();
    }
    println!(
        "samples/portrait_assets is {:.2} MiB of generated files, of a {} MiB budget ({:.1?})",
        total as f32 / (1024.0 * 1024.0),
        BUDGET / (1024 * 1024),
        started.elapsed()
    );
    assert!(
        total <= BUDGET,
        "the generated assets are {total} bytes and the budget is {BUDGET}"
    );
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().expect("a file has a directory")).expect("create");
    std::fs::write(path, bytes).expect("write");
    println!("wrote {} ({} KiB)", path.display(), bytes.len() / 1024);
}
