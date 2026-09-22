//! Isla, the islander: a character baked out of the creator's own pack, the way Ada is.
//!
//! She is the portrait's character without the portrait's budget. The camera here stands
//! twenty metres off across a bay rather than a metre and a half from a cheekbone, so the maps
//! are a quarter of the portrait's on a side and the head is not cut out onto a sheet of its
//! own — which takes what she weighs from twenty-odd megabytes to about two, and
//! `samples/seasons_assets` is committed.
//!
//! What she keeps is what the sample is about: the **bob**, whose strands take the wind, and
//! the **dress**, whose skirt is the one generated outfit that carries cloth paint — so the lee
//! behind the hut is something you can see rather than something the docs claim. Her clips are
//! `make_portrait_assets`' own, written by humanoid role rather than about a fixed axis, and
//! this module reaches across for them rather than copying them: they are a function of the
//! skeleton, and this is the same base's skeleton.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use ackee_asset::{ModelData, export_glb, load_gltf_slice};
use ackee_character::bake::{BakeOptions, bake};
use ackee_character::pack::HumanPack;
use ackee_character::recipe::{CharacterRecipe, EyeChoice, HairChoice, SkinChoice};
use ackee_character::skin::MapSizes;
use ackee_scene::character::{
    CHARACTER_SUFFIX, CharacterAsset, ClipEvent, SHAPES_SUFFIX, ShapesSidecar,
};

/// What she is called; every one of her files starts with it.
pub const STEM: &str = "Isla";

/// Where the feet land in the one-second walk cycle `make_portrait_assets::clips` writes. The
/// legs are at their extremes at the start and the middle of it, so the two contacts are just
/// past each. `Walker` turns each of these notifies into a footstep in the voice of whatever
/// she is standing on.
const FOOTSTEPS: [f32; 2] = [0.04, 0.54];

/// The shapes she keeps, of the base's fifty-two.
///
/// Three of them make a startle -- the eyes wide, the brows up and the jaw a little open --
/// which is the whole of the face this sample asks for: `Lightning` drives them when a bolt
/// comes down nearby, and nothing else here has an opinion about her face. Fifty-two sparse
/// targets over a body mesh is eight megabytes of a glb, and a sample that shipped them for one
/// flinch would be a sample that shipped a facial performance nobody plays.
pub const SHAPES: [&str; 3] = ["browInnerUp", "eyeWideLeft", "eyeWideRight"];

/// Builds Isla and returns her files by the name each takes at the asset root.
pub fn build(started: &Instant) -> BTreeMap<String, Vec<u8>> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content/humans");
    let pack = HumanPack::load(&root).expect("load content/humans");

    let options = BakeOptions {
        // A quarter of the portrait's on a side, and the head left on the body's atlas. At
        // twenty metres her whole head is a dozen pixels of the frame.
        sizes: MapSizes {
            atlas: 512,
            micro: 128,
            iris: 64,
        },
        // The head still comes off onto a sheet of its own, small though it is: cutting it is
        // also what halves the body atlas the pack painted at 2048, and a 512 head sheet weighs
        // less than the half of the body atlas it saves.
        head_map: 512,
        // One level of detail. She is never far enough away for a second to be picked, and the
        // levels below the first are more than half of what a baked character weighs.
        levels: Vec::new(),
        screen_heights: vec![1.0],
        mass: 62.0,
        ..Default::default()
    };
    let baking = Instant::now();
    let mut baked = bake(&pack.base, &recipe(), &pack, &options).expect("bake Isla");
    println!(
        "baked {} at 512 maps: {:.2} MiB across {} files ({:.1?}, {:.1?} in all)",
        baked.stem,
        baked.total_bytes() as f32 / (1024.0 * 1024.0),
        baked.all().len(),
        baking.elapsed(),
        started.elapsed()
    );

    // The clips over the base's own two. A base's walk and idle are written as a rotation about
    // a fixed axis, which swings a leg on any rig and rolls an arm in its socket on a rig bound
    // in an A-pose, as MakeHuman's is; `make_portrait_assets::clips` says the rest.
    let mut model = load_gltf_slice(Path::new("Isla.glb"), &baked.glb).expect("read the bake back");
    let skeleton = model.skeleton.clone().expect("Isla has a skeleton");
    for clip in crate::clips::all(&skeleton) {
        match model
            .animations
            .iter()
            .position(|had| had.name == clip.name)
        {
            Some(index) => model.animations[index] = clip,
            None => model.animations.push(clip),
        }
    }
    println!(
        "{STEM} plays {} clips: {}",
        model.animations.len(),
        model
            .animations
            .iter()
            .map(|clip| clip.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let dropped = keep_shapes(&mut model);
    println!(
        "kept {} of {} morph targets",
        SHAPES.len(),
        SHAPES.len() + dropped
    );
    baked.glb = export_glb(&model);

    let mut files = baked.all();
    // The bake writes a licence file for a character standing alone in a directory. Here she
    // shares one with the island, the hut, the pier and the sounds, so
    // `samples/seasons_assets/LICENSES.md` is written by hand and covers all of it.
    files.remove("LICENSES.md");
    let character = format!("{STEM}{CHARACTER_SUFFIX}");
    let text = files.get(&character).expect("the bake names the character");
    let patched = patch_character(std::str::from_utf8(text).expect("RON is text"));
    files.insert(character, patched.into_bytes());
    // The shapes side-car still names all fifty-two, and forty-nine of them are no longer in
    // the model. Move those to `missing`, which is the field that exists for exactly this: a
    // character the rig cannot make a shape for.
    let sidecar = format!("{STEM}{SHAPES_SUFFIX}");
    let text = files.get(&sidecar).expect("the bake names the shapes");
    let patched = patch_shapes(std::str::from_utf8(text).expect("RON is text"), &sidecar);
    files.insert(sidecar, patched.into_bytes());
    files
}

/// Drops every morph target but [`SHAPES`] from the model, and returns how many went.
///
/// A target is stored per primitive and named per model, so both have to be cut and the
/// animations' weight channels renumbered onto what is left. Nothing here plays a weight
/// channel -- the clips are joint poses -- but a channel pointing past the end of the list is
/// the kind of thing that fails somewhere else a year later.
fn keep_shapes(model: &mut ModelData) -> usize {
    let before = model.morph_names.len();
    let kept: Vec<usize> = model
        .morph_names
        .iter()
        .enumerate()
        .filter(|(_, name)| SHAPES.contains(&name.as_str()))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(
        kept.len(),
        SHAPES.len(),
        "the base makes every shape the sample keeps: {:?}",
        SHAPES
            .iter()
            .filter(|name| !model.morph_names.iter().any(|had| had == *name))
            .collect::<Vec<_>>()
    );
    model.morph_names = kept
        .iter()
        .map(|&index| model.morph_names[index].clone())
        .collect();
    model.morph_defaults = kept
        .iter()
        .map(|&index| model.morph_defaults.get(index).copied().unwrap_or(0.0))
        .collect();
    for primitive in &mut model.primitives {
        primitive
            .mesh
            .morph_targets
            .retain(|target| SHAPES.contains(&target.name.as_str()));
    }
    for clip in &mut model.animations {
        clip.morph_channels.clear();
    }
    before - kept.len()
}

/// The shapes side-car, cut down to the targets the model still has.
fn patch_shapes(text: &str, file: &str) -> String {
    let mut sidecar = ShapesSidecar::parse(text, Path::new(file)).expect("the bake's own file");
    let gone: Vec<String> = sidecar
        .shapes
        .keys()
        .filter(|name| !SHAPES.contains(&sidecar.shapes[*name].as_str()))
        .cloned()
        .collect();
    for name in gone {
        sidecar.shapes.remove(&name);
        sidecar.missing.push(name);
    }
    sidecar.missing.sort();
    sidecar.to_ron()
}

/// Isla, as the creator's panels hold her.
fn recipe() -> CharacterRecipe {
    CharacterRecipe {
        name: STEM.into(),
        sliders: BTreeMap::from([
            ("height".into(), 0.05),
            ("weight".into(), -0.05),
            ("shoulderWidth".into(), -0.10),
            ("jawWidth".into(), -0.20),
            ("noseWidth".into(), -0.15),
            ("eyeSize".into(), 0.20),
            ("lipFullness".into(), 0.30),
            ("cheekbones".into(), 0.30),
        ]),
        skin: SkinChoice {
            preset: "tan".into(),
            roughness: Some(0.46),
            ..Default::default()
        },
        eyes: EyeChoice {
            colour: "brown".into(),
            tint: None,
        },
        // The bob, because it is the groom the wind has most to do with: a long straight fall
        // reads as one sheet at this distance, and a crop has nothing to lift.
        hair: Some(HairChoice {
            groom: "bob".into(),
            root: Some([0.055, 0.032, 0.021]),
            tip: Some([0.140, 0.086, 0.052]),
        }),
        // The dress is the one outfit in the pack with cloth paint on it, which is why she
        // wears it: the skirt is what the wind zone behind the hut is for.
        outfits: vec!["dress".into()],
        ..Default::default()
    }
}

/// The two things the character file needs that a bake does not know about: the graph she plays
/// and where her feet land in the walk.
fn patch_character(text: &str) -> String {
    let file = format!("{STEM}{CHARACTER_SUFFIX}");
    let mut asset = CharacterAsset::parse(text, Path::new(&file)).expect("the bake's own file");
    asset.animation_graph = Some(crate::graph::FILE.to_owned());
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
