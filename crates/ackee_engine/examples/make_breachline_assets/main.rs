//! Generates everything in `samples/breachline_assets` and the game's layout tables.
//!
//! cargo run --release -p ackee_engine --example make_breachline_assets
//!
//! Breachline ships nothing that was downloaded, bought or modelled by hand: its textures are
//! drawn from seeded noise and shapes ([`textures`]), its models are built out of boxes,
//! cylinders and lumps of rock ([`mesh`], [`kit`]), its sounds are synthesized ([`sounds`]),
//! the ground of the levels that are out of doors is a heightfield written through the engine's own
//! terrain crate ([`terrain`]), and its ten levels are described once and written twice ([`levels`]) - as the scenes the
//! engine loads and as `samples/breachline_rust/src/layout.rs`, which is what the game's code
//! reads to know where things start, so that the two cannot disagree.
//!
//! The output is deterministic: the same bytes on every run and every machine.

mod image;
mod kit;
mod kit_sheet;
mod levels;
mod mesh;
mod scene;
mod sounds;
mod terrain;
mod textures;

use std::path::PathBuf;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let assets = root.join("samples/breachline_assets");
    let layout = root.join("samples/breachline_rust/src/layout.rs");

    let images = textures::write_all(&assets);
    let sounds = sounds::write_all(&assets);
    let models = levels::write_all(&assets, &layout);

    // A model nothing asked for this time is one a level used to need: clear it out, so that
    // the sample holds what it uses and nothing else.
    let mut stale = 0;
    for entry in std::fs::read_dir(assets.join("models")).expect("the models folder is there") {
        let path = entry.expect("a readable folder").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        if (name.ends_with(".glb") || name.ends_with(".gltf")) && !models.contains(&name) {
            std::fs::remove_file(&path).expect("a stale model can be removed");
            stale += 1;
        }
    }
    println!(
        "wrote {images} images, {sounds} sounds and {} models ({stale} stale ones cleared)",
        models.len()
    );
    println!("now run `cargo fmt -p breachline_rust`: layout.rs is checked in formatted");
}
