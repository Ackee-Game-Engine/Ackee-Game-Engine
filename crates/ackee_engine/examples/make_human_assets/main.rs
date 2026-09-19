//! Generates the character creator's content pack in `content/humans`: the base human with
//! all its morph targets, the strand library, the outfits, the index of sliders and presets,
//! and a `LICENSES.md` that says where every file came from.
//!
//! Everything is built by `ackee_character` out of arithmetic — no scanned data, no downloaded
//! assets, nothing copyleft — so running this again on any machine writes the same bytes, and
//! the pack is this repository's own work and CC0.
//!
//! cargo run --release -p ackee_engine --example make_human_assets

use std::path::PathBuf;
use std::time::Instant;

use ackee_character::bake::{BakeOptions, bake};
use ackee_character::pack::{HumanPack, PackOptions};
use ackee_character::recipe::{CharacterRecipe, HairChoice};

/// How large the whole pack may be. It is committed, so it has to stay small.
const BUDGET: usize = 12 * 1024 * 1024;

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content/humans");
    let started = Instant::now();

    let options = PackOptions::default();
    let pack = HumanPack::generate(&options);
    let base = &pack.base;
    let vertices: usize = base
        .model
        .primitives
        .iter()
        .map(|primitive| primitive.mesh.positions.len())
        .sum();
    let triangles: usize = base
        .model
        .primitives
        .iter()
        .map(|primitive| primitive.mesh.indices.len() / 3)
        .sum();
    println!(
        "base: {vertices} vertices, {triangles} triangles, {} joints, {} primitives, \
         {} morph targets ({} sliders, {} expressions, {} of them empty) ({:.1?})",
        base.skeleton().map_or(0, |s| s.joints.len()),
        base.model.primitives.len(),
        base.model.morph_names.len(),
        base.sliders.len(),
        base.expressions.len(),
        base.empty_expressions.len(),
        started.elapsed()
    );
    for groom in pack.grooms.values() {
        println!(
            "groom {}: {} guide strands, {} points",
            groom.name,
            groom.strand_count(),
            groom.positions.len()
        );
    }
    for outfit in pack.outfits.values() {
        println!(
            "outfit {}: covers {} of the body, {} piece(s)",
            outfit.name,
            outfit.hides.len(),
            outfit.pieces.len()
        );
        for piece in &outfit.pieces {
            // The particle count is what decides whether a piece simulates on the CPU path, so
            // it is printed for the pieces that carry paint and nothing else.
            let cloth = match piece.cloth.is_some() {
                true => format!("{} particles", piece.particle_count()),
                false => "skinned".to_owned(),
            };
            println!(
                "  {}: {} vertices, {} triangles, {cloth}",
                piece.name,
                piece.mesh.positions.len(),
                piece.mesh.indices.len() / 3,
            );
        }
    }

    let written = pack.write(&root).expect("write the pack");
    let mut total = 0;
    for (path, size) in &written {
        total += size;
        println!("wrote {} ({} KiB)", path.display(), size / 1024);
    }
    println!(
        "content/humans is {:.2} MiB of {} MiB ({:.1?})",
        total as f32 / (1024.0 * 1024.0),
        BUDGET / (1024 * 1024),
        started.elapsed()
    );
    assert!(
        total <= BUDGET,
        "the pack is {total} bytes and the budget is {BUDGET}"
    );

    // Bake one character with the pack, purely as a check that it can be: nothing is written.
    let recipe = CharacterRecipe {
        name: "Sample".into(),
        skin: Default::default(),
        eyes: Default::default(),
        hair: Some(HairChoice {
            groom: "bob".into(),
            ..Default::default()
        }),
        outfits: vec!["casual".into()],
        ..Default::default()
    };
    let baking = Instant::now();
    let baked = bake(&pack.base, &recipe, &pack, &BakeOptions::default()).expect("bake");
    println!(
        "a character at 1K maps is {:.2} MiB across {} files ({:.1?})",
        baked.total_bytes() as f32 / (1024.0 * 1024.0),
        baked.all().len(),
        baking.elapsed()
    );
}
