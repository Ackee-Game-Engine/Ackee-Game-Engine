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
//! * **Clips.** The base has a walk and an idle and nothing else, and both of them are written
//!   as a rotation about a fixed axis -- which swings a leg on any rig and rolls an arm in its
//!   socket on a rig bound in an A-pose, as MakeHuman's is. So `clips.rs` writes all five of
//!   hers by humanoid role in the model's own space: its walk and its idle over the base's two,
//!   and the get-ups the ragdoll asks for by name and the breath the graph layers on top beside
//!   them.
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
    // The skirt, carried by her pelvis rather than by whichever thigh the fit found nearest.
    // `skirt.rs` says what that was doing to it; the numbers below are the measurement, and a
    // fit that stopped needing this would print a zero rather than quietly stop mattering.
    let stride = stride(&skeleton);
    let torn = crate::skirt::worst_skinned_edge(&model, DRESS[1], &skeleton, &stride);
    let (moved, worst) = crate::skirt::carry_from_the_hips(&mut model, DRESS[1]);
    println!(
        "the skirt: {moved} vertices were carried by a leg, the worst of them {:.0}% by one femur",
        worst * 100.0,
    );
    println!(
        "  mid-stride, skinning alone pulled an edge of it to {torn:.1} times its length; now {:.1}",
        crate::skirt::worst_skinned_edge(&model, DRESS[1], &skeleton, &stride),
    );
    // The generator's own clips, over the base's two of the same names. A base's walk and idle
    // are there so that a baked character has something to play at all; the portrait is a
    // portrait, and `clips.rs` says what it wants of each of them.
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
    // The skirt's leash, which the pack sets for a dress in general and this sample sets for
    // Ada's stride. `skirt.rs` says why.
    let cloth = format!("{STEM}{}", ackee_character::outfit::CLOTH_SUFFIX);
    if let Some(text) = files.get(&cloth) {
        let patched =
            crate::skirt::patch_sidecar(std::str::from_utf8(text).expect("RON is text"), DRESS[1]);
        files.insert(cloth, patched.into_bytes());
    }
    let character = format!("{STEM}{CHARACTER_SUFFIX}");
    let text = files.get(&character).expect("the bake names the character");
    let patched = patch_character(std::str::from_utf8(text).expect("RON is text"));
    files.insert(character, patched.into_bytes());
    files
}

/// A pose in the middle of a stride, for measuring what skinning does to the skirt: the legs
/// at the extremes the stroll swings them to, and nothing else.
fn stride(skeleton: &ackee_asset::animation::Skeleton) -> Vec<ackee_asset::animation::JointPose> {
    use ackee_anim::humanoid::{HumanoidRole, Side};
    let mut pose = ackee_anim::RolePose::new(skeleton);
    let right = pose.right();
    for (side, degrees) in [(Side::Left, 26.0f32), (Side::Right, -26.0)] {
        pose.turn(
            HumanoidRole::UpperLeg(side),
            ackee_core::math::Quat::from_axis_angle(right, degrees.to_radians()),
        );
    }
    pose.pose()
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
        // Dark brown, and warm, rather than the near-black it was. Black hair gives the three
        // specular lobes nothing to be brighter than, so the whole shading model comes out as
        // one flat silhouette and the strand structure the renderer drew is thrown away.
        hair: Some(HairChoice {
            groom: "bob".into(),
            root: Some([0.062, 0.036, 0.023]),
            tip: Some([0.150, 0.092, 0.055]),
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
    for hair in &mut asset.hair {
        hair.look = Some(bob_look());
    }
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

/// How the bob is shaded.
///
/// A groom that says nothing takes `ackee_render::HairMaterial`'s defaults, and those are drawn
/// for hair in daylight: a seven-and-a-half-degree primary lobe, a full multiple-scattering
/// term through one and a half fibre widths, and a self-shadow of 1.6. Under one key at
/// f/16 that comes out as a black shape with a wash of brown down the lit side — no separated
/// highlights, so nothing says the shape is made of fibres.
///
/// What this changes and why, against Marschner et al. ("Light Scattering from Human Hair
/// Fibers", SIGGRAPH 2003, §4, which is where the defaults come from too):
///
/// * The **primary lobe is narrowed** to five degrees, at the tight end of the measured range,
///   because a narrow lobe is a band across the hair rather than a sheen over all of it. The
///   band is the thing the eye reads as "hair".
/// * The **cuticle tilt** is six degrees rather than seven and a half, which moves the
///   secondary highlight closer to the primary one; at this scale two bands a long way apart
///   read as two objects.
/// * The **azimuthal roughness** comes down with it, so the secondary highlight stays a
///   highlight instead of being smeared round the fibre.
/// * **Specular counts half again**, and the **scattering term a little less and through less
///   hair**, which is the trade a dark brown wants: the colour is dark enough that what is
///   seen of it is nearly all surface.
/// * The **self-shadow** comes down to 1.2, because the groom is twice as dense as the one the
///   1.6 was chosen for and the mass had gone solid black inside its own shadow.
fn bob_look() -> ackee_scene::format::HairMaterialDesc {
    ackee_scene::format::HairMaterialDesc {
        cuticle_tilt: -6.0,
        longitudinal_roughness: 5.0,
        azimuthal_roughness: 0.22,
        specular: 1.5,
        scatter: 0.85,
        scatter_depth: 1.1,
        self_shadow: 1.2,
        ..Default::default()
    }
}
