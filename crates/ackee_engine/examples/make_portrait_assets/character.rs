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
use ackee_character::pack::HumanPack;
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

/// The primitives the variants dress: the outfit's name in the recipe and the piece that
/// simulates. The creator gives a garment's simulated region a primitive of its own, so the
/// wardrobe has to recolour both or Ada changes her bodice and keeps her skirt.
const DRESS: [&str; 2] = ["dress", ackee_character::outfit::SKIRT];

/// Where the feet land in the base's one-second walk cycle. The legs are at their extremes at
/// the start and the middle of it, so the two contacts are just past each.
const FOOTSTEPS: [f32; 2] = [0.04, 0.54];

/// Builds Ada and returns her files by the name each takes at the asset root.
///
/// A bake names its files by their bare names because they name each other that way, so all of
/// this belongs at the root of `samples/portrait_assets` rather than in a directory of its own.
pub fn build(started: &Instant) -> BTreeMap<String, Vec<u8>> {
    // The committed pack, rather than one generated here: `content/humans` is now the processed
    // subset of MakeHuman's CC0 library, which no amount of arithmetic reproduces.
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../content/humans");
    let pack = HumanPack::load(&root).expect("load content/humans");
    println!(
        "pack: {} sliders, {} grooms, {} outfits, {} painted maps ({:.1?})",
        pack.base.sliders.len(),
        pack.grooms.len(),
        pack.outfits.len(),
        pack.textures.len(),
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
    for name in DRESS {
        let piece = model
            .primitives
            .iter()
            .find(|primitive| primitive.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("the bake wears `{name}`"));
        println!(
            "the {name} is {} vertices and {} triangles",
            piece.mesh.positions.len(),
            piece.mesh.indices.len() / 3
        );
    }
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
        outfits: vec![DRESS[0].into()],
        ..Default::default()
    }
}

/// Adds the two wardrobe variants over the dress.
///
/// A variant names a material per primitive; every primitive the variant does not name keeps
/// the material it has, so the skin, the eyes, the teeth and the hair are untouched and only
/// the dress changes.
fn add_variants(model: &mut ModelData) {
    let pieces: Vec<usize> = DRESS
        .iter()
        .map(|&name| {
            model
                .primitives
                .iter()
                .position(|primitive| primitive.name.as_deref() == Some(name))
                .unwrap_or_else(|| panic!("the bake wears `{name}`"))
        })
        .collect();
    let base = model.primitives[pieces[0]]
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
    // The bodice and the skirt are one garment wearing one material, so a variant has to name
    // both: naming only the bodice would change half a dress.
    for piece in pieces {
        model.primitives[piece].variant_materials = mapping.clone();
    }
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
