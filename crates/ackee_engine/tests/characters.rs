//! Characters in a scene: every primitive of a model, the outfit a character file names, the
//! morph weights its clips drive, and the things that hang off its joints.
//!
//! The figure is `ackee_asset::test_human`, written into a scratch asset directory as a `.glb`
//! -- 150 joints, six primitives over five materials, fifty-two ARKit shapes and a material
//! variant -- so the tests meet it the way the importer does rather than through a fixture
//! anybody has to keep in the repository.
//!
//! The drawing half needs a GPU; those tests skip (and say so) when no adapter is available,
//! unless `ACKEE_REQUIRE_GPU=1` is set. Everything the simulation does -- the animator, the
//! morph weights, the sockets -- runs headless, and is tested headless.

use std::path::{Path, PathBuf};

use ackee_engine::animation::{Animator, update_animations};
use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};
use ackee_engine::characters::{Character, Socket, update_sockets};
use ackee_engine::game::{set_character_variant, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{MeshParts, MorphWeights, RenderError, SkinnedMeshRenderer};
use ackee_engine::scene::format::SceneFile;

/// Material indices of the generated figure, as `ackee_asset::test_human` names them.
const TEETH_COLOUR: [f32; 4] = [0.95, 0.93, 0.88, 1.0];
const CLOTH_COLOUR: [f32; 4] = [0.2, 0.3, 0.5, 1.0];

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A fresh asset directory with the figure in it as `models/human.glb`.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/characters")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    // A coarse figure: the tests count primitives and joints, not triangles.
    let glb = test_human_glb(TestHumanOptions {
        joints: 150,
        segments: 4,
    });
    std::fs::write(dir.join("models/human.glb"), glb).unwrap();
    dir
}

fn world_with(dir: &Path, scene: &str, renderer: Option<Renderer>) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    if let Some(renderer) = renderer {
        world.insert_resource(renderer);
    }
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// The figure's six primitives become a skinned renderer and five more parts, each with its
/// own material; a one-primitive model still becomes one renderer and nothing else.
#[test]
fn every_primitive_of_a_model_is_drawn() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("primitives");
    let robot = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/demo_assets/models/robot.gltf")
        .to_string_lossy()
        .replace('\\', "/");
    let scene = format!(
        r#"(entities: [
            (name: Some("Human"), mesh: Some(Gltf("models/human.glb"))),
            (name: Some("Robot"), mesh: Some(Gltf("{robot}"))),
        ])"#
    );
    let world = world_with(&dir, &scene, Some(renderer));

    let human = named(&world, "Human");
    assert!(
        world.get::<SkinnedMeshRenderer>(human).is_some(),
        "the model is skinned, so slot 0 is a skinned renderer"
    );
    let parts = world.get::<MeshParts>(human).expect("five more primitives");
    assert_eq!(parts.parts.len(), 5);
    let slot0 = world.get::<SkinnedMeshRenderer>(human).unwrap();
    let materials: Vec<_> = std::iter::once(slot0.material)
        .chain(parts.parts.iter().map(|part| part.material))
        .collect();
    let meshes: Vec<_> = std::iter::once(slot0.mesh)
        .chain(parts.parts.iter().map(|part| part.mesh))
        .collect();
    fn distinct<T: Copy + PartialEq>(handles: &[T]) -> usize {
        let mut seen: Vec<T> = Vec::new();
        for &handle in handles {
            if !seen.contains(&handle) {
                seen.push(handle);
            }
        }
        seen.len()
    }
    assert_eq!(distinct(&meshes), 6, "each primitive has its own mesh");
    assert_eq!(
        distinct(&materials),
        5,
        "five materials over six primitives: the body and the head share the skin"
    );

    // The robot is one primitive, as it has always been.
    let robot = named(&world, "Robot");
    assert!(world.get::<MeshParts>(robot).is_none());
    assert!(world.get::<MorphWeights>(robot).is_none());
    assert_eq!(
        world.query_ref::<&MeshParts>().count(),
        1,
        "only the figure has parts"
    );
}

/// A character file dresses the primitives: the variant it names puts the teeth material on
/// the clothes, and switching the variant at runtime puts them back.
#[test]
fn a_character_wears_its_variant_and_can_change() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("variant");
    std::fs::write(
        dir.join("human.character.ron"),
        "(model: \"models/human.glb\")",
    )
    .unwrap();
    let scene = r#"(entities: [
        (name: Some("Guard"), character: Some((
            asset: "human.character.ron",
            variant: Some("Formal"),
        ))),
    ])"#;
    let mut world = world_with(&dir, scene, Some(renderer));
    let guard = named(&world, "Guard");

    assert_eq!(
        world.get::<Character>(guard).unwrap().variant.as_deref(),
        Some("Formal")
    );
    assert!(
        world.get::<SkinnedMeshRenderer>(guard).is_some(),
        "a character with no mesh draws its character's model"
    );
    // The clothes are the sixth primitive, so the fifth part.
    let clothes = |world: &World| {
        let material = world.get::<MeshParts>(guard).unwrap().parts[4].material;
        world
            .resource::<Renderer>()
            .unwrap()
            .material_desc(material)
            .unwrap()
            .base_color
    };
    assert_eq!(
        clothes(&world),
        TEETH_COLOUR,
        "the Formal variant puts the teeth material on the clothes"
    );

    assert!(set_character_variant(&mut world, guard, "Casual"));
    assert_eq!(clothes(&world), CLOTH_COLOUR, "back to the cloth material");
    assert_eq!(
        world.get::<Character>(guard).unwrap().variant.as_deref(),
        Some("Casual")
    );
    assert!(
        !set_character_variant(&mut world, guard, "Ballgown"),
        "a variant the model has not got changes nothing"
    );
}

/// A character's materials map replaces a glTF material by name, whatever the variant says.
#[test]
fn a_character_material_file_replaces_one_by_name() {
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let dir = assets("materials");
    std::fs::create_dir_all(dir.join("materials")).unwrap();
    std::fs::write(
        dir.join("materials/wool.material.ron"),
        "(base_color: (0.1, 0.9, 0.2, 1.0), roughness: 0.9)",
    )
    .unwrap();
    std::fs::write(
        dir.join("human.character.ron"),
        "(model: \"models/human.glb\", materials: { \"Cloth\": \"materials/wool.material.ron\" })",
    )
    .unwrap();
    let scene = r#"(entities: [
        (name: Some("Guard"), character: Some((asset: "human.character.ron"))),
    ])"#;
    let world = world_with(&dir, scene, Some(renderer));
    let guard = named(&world, "Guard");
    let parts = world.get::<MeshParts>(guard).unwrap();
    let desc = world
        .resource::<Renderer>()
        .unwrap()
        .material_desc(parts.parts[4].material)
        .unwrap();
    assert_eq!(desc.base_color, [0.1, 0.9, 0.2, 1.0]);
}

/// The morph weights a character spawns with, and what a clip does to them: `Talk` opens the
/// jaw to 0.75 half a second in, and leaves the resting shape the character was given.
#[test]
fn a_clip_drives_the_morph_weights() {
    let dir = assets("morphs");
    std::fs::write(
        dir.join("human.character.ron"),
        "(model: \"models/human.glb\", morphs: { \"cheekPuff\": 0.3 })",
    )
    .unwrap();
    let scene = r#"(entities: [
        (name: Some("Talker"),
         character: Some((asset: "human.character.ron")),
         animator: Some((clip: Some("Talk")))),
        (name: Some("Walker"),
         character: Some((asset: "human.character.ron")),
         animator: Some((clip: Some("Walk")))),
    ])"#;
    // Headless: there is nothing to draw, but the animator and the weights are the same.
    let mut world = world_with(&dir, scene, None);
    let talker = named(&world, "Talker");
    let model = ackee_engine::asset::test_human::test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
    });
    let jaw = model.morph_index("jawOpen").unwrap();
    let cheek = model.morph_index("cheekPuff").unwrap();
    let smile = model.morph_index("mouthSmileLeft").unwrap();

    let weights = |world: &World| world.get::<MorphWeights>(talker).unwrap().weights.clone();
    let start = weights(&world);
    assert_eq!(start.len(), 52);
    assert_eq!(start[cheek], 0.3, "the character's own resting shape");
    assert_eq!(start[jaw], 0.0);

    let walker = named(&world, "Walker");
    assert_eq!(
        world.get::<MorphWeights>(walker).unwrap().weights[cheek],
        0.3
    );

    update_animations(&mut world, 0.5);
    let played = weights(&world);
    assert!((played[jaw] - 0.75).abs() < 1e-6, "{}", played[jaw]);
    assert!((played[smile] - 0.5).abs() < 1e-6, "{}", played[smile]);
    // glTF keys morph weights as one vector over every target of the mesh, so a face clip
    // says something about all fifty-two whether its author meant to or not: `Talk` holds
    // the cheeks at zero, and that is the clip's word, not a gap in it.
    assert_eq!(played[cheek], 0.0);
    // `Walk` keys no weights at all, so the character's resting shape stands.
    assert_eq!(
        world.get::<MorphWeights>(walker).unwrap().weights[cheek],
        0.3,
        "a body clip leaves the face where the character set it"
    );
    assert_eq!(
        world.get::<Animator>(talker).unwrap().current(),
        Some("Talk")
    );
}

/// A child socketed to the figure's right hand follows the hand, and a socket the character
/// names carries its own offset in front of the child's.
#[test]
fn a_socketed_child_rides_the_joint() {
    let dir = assets("sockets");
    std::fs::write(
        dir.join("human.character.ron"),
        "(model: \"models/human.glb\", sockets: [(name: \"grip\", joint: \"rightHand\", \
         translation: (0.0, -0.02, 0.05))])",
    )
    .unwrap();
    let scene = r#"(entities: [
        (name: Some("Human"),
         character: Some((asset: "human.character.ron")),
         animator: Some((clip: Some("Walk"))),
         children: [
            (name: Some("Torch"), socket: Some((joint: "rightHand", translation: (0.1, 0.0, 0.0)))),
            (name: Some("Ring"), socket: Some((joint: "grip"))),
            (name: Some("Lost"), socket: Some((joint: "leftAntenna"))),
         ]),
    ])"#;
    let mut world = world_with(&dir, scene, None);
    let human = named(&world, "Human");

    // Half a second into the walk, with the arm swung.
    update_animations(&mut world, 0.5);
    update_sockets(&mut world);

    let (torch, ring, lost) = (
        named(&world, "Torch"),
        named(&world, "Ring"),
        named(&world, "Lost"),
    );
    let at = |world: &World, entity| world.get::<Transform>(entity).unwrap().translation;
    let animator = world.get::<Animator>(human).unwrap();
    let hand = animator.joint_index("rightHand").expect("a right hand");
    let globals = animator.skeleton().global_poses(&animator.final_pose());
    let expected = |offset: Vec3| globals[hand].transform_point3(offset);

    let held = expected(Vec3::new(0.1, 0.0, 0.0));
    assert!(
        at(&world, torch).abs_diff_eq(held, 1e-4),
        "{} vs {held}",
        at(&world, torch)
    );
    let worn = expected(Vec3::new(0.0, -0.02, 0.05));
    assert!(
        at(&world, ring).abs_diff_eq(worn, 1e-4),
        "the character socket's own offset: {} vs {worn}",
        at(&world, ring)
    );
    assert_eq!(
        world.get::<Socket>(lost).unwrap().joint_index(),
        None,
        "a name that is neither a joint nor a character socket binds to nothing"
    );
    assert_eq!(
        at(&world, lost),
        Vec3::ZERO,
        "and the entity stays where the scene put it"
    );

    // The hand moves on; so does what it is holding.
    let before = at(&world, torch);
    update_animations(&mut world, 0.25);
    update_sockets(&mut world);
    assert!(
        before.distance(at(&world, torch)) > 1e-3,
        "the walk swings the arm: {before} -> {}",
        at(&world, torch)
    );
}
