//! Generates the character creator's content pack in `content/humans`: the base human with
//! all its morph targets, the strand library, the outfits, the painted skins and eyes, the
//! index of sliders and presets, and a `LICENSES.md` that says where every file came from.
//!
//! The pack is built out of **MakeHuman's CC0 asset library**, which this repository does not
//! commit: `scripts/fetch-makehuman.ps1` (or the `.sh`) unpacks it into `target/makehuman-src`,
//! and this generator reads it from there. What is committed is the processed subset the
//! engine, the samples and the tests load.
//!
//! With no library on the disk it falls back to the base `ackee_character` generates out of
//! arithmetic, which is what the crate's own tests use and what the pack was before Phase 20's
//! last pass. That fallback writes a different, smaller pack: run it by accident and the
//! committed one is overwritten with a mannequin, so it says so loudly.
//!
//! Either way it is a pure function of its input — nothing here reads the clock or a random
//! source — so running it again on any machine writes the same bytes.
//!
//! cargo run --release -p ackee_engine --example make_human_assets

use std::path::PathBuf;
use std::time::Instant;

use ackee_character::bake::{BakeOptions, bake};
use ackee_character::makehuman::Library;
use ackee_character::pack::{HumanPack, PackOptions};
use ackee_character::recipe::{CharacterRecipe, HairChoice};

/// How large the whole pack may be. It is committed, so it has to stay small: the six painted
/// skins are most of it and each is a 2K atlas, and the five eye charts are 1K each because a
/// close-up of a face is mostly the iris.
const BUDGET: usize = 48 * 1024 * 1024;

fn main() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.join("../../content/humans");
    let library = manifest.join("../../target/makehuman-src");
    let started = Instant::now();

    let options = PackOptions::default();
    let pack = match Library::is_at(&library) {
        true => {
            println!("building from {}", library.display());
            let mut library = Library::at(&library).expect("open the library");
            library.pack(&options).expect("build the pack")
        }
        false => {
            println!(
                "!! {} is not there, so this is the generated fallback base and NOT the pack\n\
                 !! this repository commits. Run scripts/fetch-makehuman.ps1 (or the .sh) first.",
                library.display()
            );
            HumanPack::generate(&options)
        }
    };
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
    if let Some(skeleton) = base.skeleton() {
        let height = base.model.primitives[base.body_primitive()]
            .mesh
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::MIN, f32::max);
        println!(
            "     {height:.3} m tall, {} humanoid roles resolved",
            ackee_anim::retarget::RetargetProfile::detect(skeleton)
                .roles
                .len()
        );
    }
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
