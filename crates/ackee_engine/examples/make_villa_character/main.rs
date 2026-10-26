//! Bakes the visitor who walks the villa's tour, out of the character creator's own pack
//! (Phase 20), into `samples/villa_assets`.
//!
//! The villa used to have the demo robot strolling across its terrace. Phase 71 puts a person
//! there instead: a man in the pack's casual suit with the short crop, baked from a recipe of
//! a few sliders the way the creator's panels would hold it. Everything the bake reads is
//! `content/humans` -- the processed subset of MakeHuman's CC0 library -- so the result is CC0
//! too, and two runs write the same bytes.
//!
//! What the bake does not write is added as the portrait does it: the walk is the portrait's
//! own role-posed clip (`make_portrait_assets/clips.rs`, shared rather than copied), because
//! the base's walk swings an A-posed arm the wrong way. The villa plays it with a plain
//! animator rather than a graph, so the character file names no graph, and its footsteps are
//! marked where the feet land.
//!
//! cargo run --release -p ackee_engine --example make_villa_character

#[path = "../make_portrait_assets/clips.rs"]
mod clips;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ackee_asset::{export_glb, load_gltf_slice};
use ackee_character::bake::{BakeOptions, bake};
use ackee_character::pack::HumanPack;
use ackee_character::recipe::{CharacterRecipe, EyeChoice, HairChoice, SkinChoice};
use ackee_scene::character::{CHARACTER_SUFFIX, CharacterAsset, ClipEvent};

/// What he is called; every one of his files starts with it.
const STEM: &str = "Tomaso";

/// Where his feet land in the one-second walk cycle (the portrait's numbers: the cycle is the
/// same clip).
const FOOTSTEPS: [f32; 2] = [0.04, 0.54];

/// How much of `samples/villa_assets` the character may take. He is seen across a terrace and
/// down a passage, never closer than a couple of metres, so his maps are the bake's 1K set with
/// a 1K head sheet rather than the portrait's 2K, he has no face shapes, and he has the two
/// coarser levels a figure at that distance wants. The model still carries its own copies of
/// the maps the material files name loose beside it, which is about a quarter of this.
const BUDGET: usize = 17 * 1024 * 1024;

fn main() {
    let started = Instant::now();
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let out = manifest.join("../../samples/villa_assets");
    let pack = HumanPack::load(&manifest.join("../../content/humans")).expect("content/humans");

    let options = BakeOptions {
        head_map: 1024,
        ..Default::default()
    };
    let mut baked = bake(&pack.base, &recipe(), &pack, &options).expect("bake the visitor");

    // The walk and the idle written by role, over the base's two.
    let mut model = load_gltf_slice(Path::new("Tomaso.glb"), &baked.glb).expect("read it back");
    let skeleton = model
        .skeleton
        .clone()
        .expect("a baked character has a skeleton");
    for clip in clips::all(&skeleton) {
        match model
            .animations
            .iter()
            .position(|had| had.name == clip.name)
        {
            Some(index) => model.animations[index] = clip,
            None => model.animations.push(clip),
        }
    }
    // No face: the visitor is seen walking, never close enough for an expression to read, and
    // the fifty-two ARKit shapes are most of what a baked character weighs.
    for primitive in &mut model.primitives {
        primitive.mesh.morph_targets.clear();
    }
    model.morph_names.clear();
    model.morph_defaults.clear();
    baked.glb = export_glb(&model);

    let mut files: BTreeMap<String, Vec<u8>> = baked.all();
    // The villa's own LICENSES.md covers him, with everything else in the folder.
    files.remove("LICENSES.md");
    files.remove(&format!("{STEM}.shapes.ron"));
    let character = format!("{STEM}{CHARACTER_SUFFIX}");
    let text = std::str::from_utf8(&files[&character])
        .expect("RON is text")
        .to_owned();
    files.insert(character, patch_character(&text).into_bytes());

    let mut total = 0;
    for (name, bytes) in &files {
        let path = out.join(name);
        std::fs::write(&path, bytes).expect("write");
        println!("wrote {} ({} KiB)", path.display(), bytes.len() / 1024);
        total += bytes.len();
    }
    println!(
        "{STEM} is {:.2} MiB in {} files, of a {} MiB budget ({:.1?})",
        total as f32 / (1024.0 * 1024.0),
        files.len(),
        BUDGET / (1024 * 1024),
        started.elapsed()
    );
    assert!(total <= BUDGET, "{total} bytes is over the {BUDGET} budget");
}

/// The visitor, as the creator's panels hold him: a man in his thirties, a little taller than
/// the base, in the casual suit, with hazel eyes and dark hair cut short.
fn recipe() -> CharacterRecipe {
    CharacterRecipe {
        name: STEM.into(),
        sliders: BTreeMap::from([
            ("gender".into(), 0.9),
            ("age".into(), 0.1),
            ("height".into(), 0.2),
            ("muscle".into(), 0.15),
            ("shoulderWidth".into(), 0.1),
            ("jawWidth".into(), 0.2),
            ("noseLength".into(), 0.15),
            ("browHeight".into(), -0.1),
        ]),
        skin: SkinChoice {
            preset: "tan".into(),
            roughness: Some(0.48),
            ..Default::default()
        },
        eyes: EyeChoice {
            colour: "hazel".into(),
            tint: None,
        },
        hair: Some(HairChoice {
            groom: "short_crop".into(),
            root: Some([0.045, 0.03, 0.02]),
            tip: Some([0.09, 0.062, 0.04]),
        }),
        outfits: vec!["casual".into()],
        ..Default::default()
    }
}

/// The character file a bake writes, with his footsteps marked on the walk and no face.
fn patch_character(text: &str) -> String {
    let mut asset = CharacterAsset::parse(text, Path::new("Tomaso.character.ron"))
        .expect("the bake's own file");
    asset.shapes = None;
    asset.face = None;
    asset.events.insert(
        "Walk".to_owned(),
        FOOTSTEPS
            .iter()
            .map(|&time| ClipEvent {
                time,
                name: "Footstep".into(),
            })
            .collect(),
    );
    asset.to_ron()
}
