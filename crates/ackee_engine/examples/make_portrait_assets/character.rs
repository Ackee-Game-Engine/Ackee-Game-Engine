//! Ada: the character the portrait is of, baked out of the creator's own pack.
//!
//! The recipe names sliders, a skin preset, an eye colour, the bob (with the brows and lashes
//! every character wears) and the dress, which is the one generated outfit that carries cloth
//! paint. `ackee_character::bake` turns that into a glTF and its side-cars, all of them
//! byte-identical on every run.
//!
//! Two things are then added to the baked model, because a bake writes neither:
//!
//! * **Material variants.** A bake wears the outfits its recipe names and has no way to take
//!   one off again, and it writes no `KHR_materials_variants`, so a baked character has
//!   nothing for `set_character_variant` to switch. The model is read back in, two variants
//!   are added over the dress's material, and it is written out again. `Wardrobe` cycles
//!   those.
//! * **Clips.** The base has a walk and an idle and nothing else, so the get-ups the ragdoll
//!   asks for by name and the breath the graph layers on top are generated here and added to
//!   the same model.
//!
//! Both are pure functions of the bake, so the result is still the same bytes on every run.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use ackee_asset::{MaterialData, ModelData, export_glb, load_gltf_slice};
use ackee_character::bake::{BakeOptions, bake};
use ackee_character::pack::{HumanPack, PackOptions};
use ackee_character::recipe::{CharacterRecipe, EyeChoice, HairChoice, SkinChoice};
use ackee_scene::character::{CHARACTER_SUFFIX, CharacterAsset, ClipEvent};

/// What Ada is called; every one of her files starts with it.
pub const STEM: &str = "Ada";

/// The outfits `Wardrobe` cycles, which are material variants of the one dress. The character
/// file starts her in the first.
pub const VARIANTS: [&str; 2] = ["Ivory", "Indigo"];

/// The dress under each variant: linear base colour and roughness. The baked dress is the
/// claret the outfit library paints; these two are what the wardrobe has beside it.
const VARIANT_DRESS: [([f32; 4], f32); 2] = [
    ([0.780, 0.735, 0.660, 1.0], 0.62),
    ([0.075, 0.095, 0.230, 1.0], 0.54),
];

/// The primitive the variants dress, which is the outfit's name in the recipe.
const DRESS: &str = "dress";

/// Where the feet land in the base's one-second walk cycle. The legs are at their extremes at
/// the start and the middle of it, so the two contacts are just past each.
const FOOTSTEPS: [f32; 2] = [0.04, 0.54];

/// Builds Ada and returns her files by the name each takes at the asset root.
///
/// A bake names its files by their bare names because they name each other that way, so all of
/// this belongs at the root of `samples/portrait_assets` rather than in a directory of its own.
pub fn build(started: &Instant) -> BTreeMap<String, Vec<u8>> {
    let pack = HumanPack::generate(&PackOptions::default());
    println!(
        "pack: {} sliders, {} grooms, {} outfits ({:.1?})",
        pack.base.sliders.len(),
        pack.grooms.len(),
        pack.outfits.len(),
        started.elapsed()
    );

    let recipe = recipe();
    // One level of detail. The camera never leaves the room, and the levels below the first
    // are more than half of what a baked character weighs.
    let options = BakeOptions {
        levels: Vec::new(),
        screen_heights: vec![1.0],
        ..Default::default()
    };
    let baking = Instant::now();
    let mut baked = bake(&pack.base, &recipe, &pack, &options).expect("bake Ada");
    println!(
        "baked {} at 1K maps: {:.2} MiB across {} files ({:.1?})",
        baked.stem,
        baked.total_bytes() as f32 / (1024.0 * 1024.0),
        baked.all().len(),
        baking.elapsed()
    );

    let mut model = load_gltf_slice(Path::new("Ada.glb"), &baked.glb).expect("read the bake back");
    add_variants(&mut model);
    let skeleton = model.skeleton.clone().expect("Ada has a skeleton");
    model.animations.extend(crate::clips::extra(&skeleton));
    println!(
        "Ada plays {} clips: {}",
        model.animations.len(),
        model
            .animations
            .iter()
            .map(|clip| clip.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let dress = model
        .primitives
        .iter()
        .find(|primitive| primitive.name.as_deref() == Some(DRESS))
        .expect("the bake wears the dress");
    println!(
        "the dress is {} vertices and {} triangles",
        dress.mesh.positions.len(),
        dress.mesh.indices.len() / 3
    );
    baked.glb = export_glb(&model);

    let mut files = baked.all();
    // The bake writes a licence file of its own for a character standing alone in a directory.
    // Here the character shares one with the room, the graph, the performance and the lawn, so
    // `samples/portrait_assets/LICENSES.md` is written by hand and covers all of it.
    files.remove("LICENSES.md");
    let character = format!("{STEM}{CHARACTER_SUFFIX}");
    let text = files.get(&character).expect("the bake names the character");
    let patched = patch_character(std::str::from_utf8(text).expect("RON is text"));
    files.insert(character, patched.into_bytes());
    let ragdoll = format!("{STEM}.ragdoll.ron");
    let text = files
        .get(&ragdoll)
        .expect("the bake names the ragdoll")
        .clone();
    let patched = patch_ragdoll(std::str::from_utf8(&text).expect("RON is text"));
    // The bake's own ragdoll is kept beside the one the scene uses, whole. It is nine
    // kilobytes, `crates/ackee_engine/tests/portrait.rs` holds the engine to it, and the day
    // the foot ray stops hitting a character's own bones the scene changes one line to name
    // it and this copy goes away again. See `RAGDOLL_LEAVES_OUT`.
    files.insert(format!("{STEM}.full.ragdoll.ron"), text);
    files.insert(ragdoll, patched.into_bytes());
    files
}

/// Ada, as the creator's panels hold her.
fn recipe() -> CharacterRecipe {
    CharacterRecipe {
        name: STEM.into(),
        sliders: BTreeMap::from([
            ("height".into(), 0.15),
            ("weight".into(), -0.10),
            ("shoulderWidth".into(), -0.20),
            ("headSize".into(), 0.05),
            ("jawWidth".into(), -0.35),
            ("chinLength".into(), -0.15),
            ("noseLength".into(), -0.20),
            ("noseWidth".into(), -0.25),
            ("eyeSize".into(), 0.30),
            ("eyeSpacing".into(), 0.10),
            ("lipFullness".into(), 0.40),
            ("cheekbones".into(), 0.45),
            ("browHeight".into(), 0.20),
        ]),
        skin: SkinChoice {
            preset: "olive".into(),
            roughness: Some(0.42),
            ..Default::default()
        },
        eyes: EyeChoice {
            colour: "green".into(),
            tint: None,
        },
        hair: Some(HairChoice {
            groom: "bob".into(),
            root: Some([0.045, 0.030, 0.022]),
            tip: Some([0.105, 0.070, 0.048]),
        }),
        // The dress is the one outfit in the pack with cloth paint on it, which is why it is
        // the one the portrait wears: the skirt is what the fan is for.
        outfits: vec![DRESS.into()],
        ..Default::default()
    }
}

/// Adds the two wardrobe variants over the dress.
///
/// A variant names a material per primitive; every primitive the variant does not name keeps
/// the material it has, so the skin, the eyes, the teeth and the hair are untouched and only
/// the dress changes.
fn add_variants(model: &mut ModelData) {
    let dress = model
        .primitives
        .iter()
        .position(|primitive| primitive.name.as_deref() == Some(DRESS))
        .expect("the bake wears the dress");
    let base = model.primitives[dress]
        .material
        .map(|index| model.materials[index].clone())
        .unwrap_or_default();
    model.variants = VARIANTS.iter().map(|&name| name.to_owned()).collect();
    let mut mapping = Vec::new();
    for (variant, (colour, roughness)) in VARIANT_DRESS.iter().enumerate() {
        let material = MaterialData {
            name: Some(format!("Dress{}", VARIANTS[variant])),
            base_color_factor: *colour,
            roughness_factor: *roughness,
            ..base.clone()
        };
        mapping.push((variant, model.materials.len()));
        model.materials.push(material);
    }
    model.primitives[dress].variant_materials = mapping;
}

/// The three things the character file needs that a bake does not know about: the graph she
/// plays, the variant she is wearing when the scene opens, and where her feet land.
fn patch_character(text: &str) -> String {
    let mut asset =
        CharacterAsset::parse(text, Path::new("Ada.character.ron")).expect("the bake's own file");
    asset.animation_graph = Some(crate::graph::FILE.to_owned());
    asset.variant = Some(VARIANTS[0].to_owned());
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

/// Bones the sample's ragdoll leaves out, and why.
///
/// **This is a workaround for an engine bug, not a design.** Foot placement casts one ray per
/// foot straight down from `max_step` above the animated ankle, and
/// `ackee_physics::Physics::raycast_layers` excludes only the ray's own entity's rigid body —
/// not the ragdoll bone bodies it keeps for that same entity. A character carrying a ragdoll
/// therefore starts every foot ray inside its own shin capsule, which answers a hit at the
/// ray's origin, and the sole is planted `max_step + ankle_height` (0.43 m with the defaults)
/// above the ground it is standing on.
///
/// Ada needs both: a ragdoll for the knockdown and her feet on the lawn. Until the ray
/// excludes the character's own bones, the shins and feet are left out of her ragdoll, which
/// puts nothing in the rays' way and costs her stiff lower legs for the second and a half she
/// is down. Put them back the moment the ray is fixed.
const RAGDOLL_LEAVES_OUT: [&str; 4] = ["leftLowerLeg", "leftFoot", "rightLowerLeg", "rightFoot"];

fn patch_ragdoll(text: &str) -> String {
    let mut asset = ackee_ragdoll::RagdollAsset::parse(text, Path::new("Ada.ragdoll.ron"))
        .expect("the bake's own file");
    asset
        .bones
        .retain(|bone| !RAGDOLL_LEAVES_OUT.contains(&bone.bone.as_str()));
    // The mass shares are normalised when the ragdoll is built, so dropping four bones spreads
    // their share over the rest rather than making her lighter.
    asset.to_ron()
}
