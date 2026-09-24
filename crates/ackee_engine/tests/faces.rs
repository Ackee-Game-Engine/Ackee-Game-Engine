//! Faces on a character: a recorded performance driving the model's shapes, a face map
//! redirecting one of them, a manual weight over both, blinking when nothing is playing, and
//! what goes on the wire.
//!
//! The figure is `ackee_asset::test_human`, which carries all fifty-two ARKit shapes, written
//! into a scratch asset directory as a `.glb`. Headless: a face is morph weights and joint
//! rotations, and neither needs a GPU.

use std::path::{Path, PathBuf};

use ackee_engine::anim::face::{FaceFrame, FacePerformance};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::face::arkit_index;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::FixedTime;
use ackee_engine::faces::{
    FacePlayer, SHAPE_COUNT, face_play_performance, face_set_weight, face_stop, update_faces,
};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::render::MorphWeights;
use ackee_engine::scene::format::SceneFile;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/faces")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    let model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    dir
}

/// A performance that opens the jaw and holds it there.
fn jaw_open() -> FacePerformance {
    let jaw = arkit_index("jawOpen").expect("an ARKit shape");
    let frames = (0..61)
        .map(|index| {
            let mut frame = FaceFrame::default();
            frame.weights[jaw] = (index as f32 / 30.0).min(1.0);
            frame
        })
        .collect();
    FacePerformance { rate: 60.0, frames }
}

const SCENE: &str = r#"(entities: [
    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
])"#;

fn write_character(dir: &Path, face: &str) {
    // A rig file, so the character gets the runtime Phase 20 attaches (which is what brings
    // the face with it).
    let rig = ackee_engine::anim::RigAsset::detect(
        test_human(TestHumanOptions {
            joints: 150,
            segments: 4,
            ..Default::default()
        })
        .skeleton
        .as_ref()
        .unwrap(),
    );
    std::fs::write(dir.join("hero.rig.ron"), rig.to_ron()).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        format!("(model: \"models/human.glb\", rig: Some(\"hero.rig.ron\"){face})"),
    )
    .unwrap();
}

fn world_with(dir: &Path) -> World {
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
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

/// One fixed step of the parts of the schedule these tests care about.
fn step(world: &mut World) {
    ackee_engine::animation::update_animations_fixed(world, 1.0 / 60.0);
    update_faces(world);
}

/// The weight of one morph target by name.
fn morph(world: &World, entity: Entity, name: &str) -> f32 {
    let model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let index = model
        .morph_names
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("the figure has no `{name}` shape"));
    world
        .get::<MorphWeights>(entity)
        .expect("morph weights")
        .weights[index]
}

#[test]
fn a_performance_drives_the_shapes_a_map_redirects_them_and_a_manual_weight_wins() {
    let dir = scratch("performance");
    write_character(&dir, "");
    std::fs::write(dir.join("line.facecap.ron"), jaw_open().to_ron()).unwrap();
    let mut world = world_with(&dir);
    let hero = named(&world, "Hero");
    assert!(
        world.get::<FacePlayer>(hero).is_some(),
        "a character with shapes gets a face",
    );

    // Without a map, `jawOpen` drives the target of the same name.
    assert!(face_play_performance(
        &mut world,
        hero,
        "line.facecap.ron",
        false
    ));
    for _ in 0..40 {
        step(&mut world);
    }
    let opened = morph(&world, hero, "jawOpen");
    assert!(opened > 0.9, "the jaw opened: {opened}");
    assert_eq!(
        world.get::<FacePlayer>(hero).unwrap().performance(),
        Some("line.facecap.ron"),
    );

    // The same performance through a map that sends `jawOpen` somewhere else instead.
    let dir = scratch("mapped");
    write_character(&dir, ", face: Some((map: Some(\"hero.facemap.ron\")))");
    std::fs::write(dir.join("line.facecap.ron"), jaw_open().to_ron()).unwrap();
    std::fs::write(
        dir.join("hero.facemap.ron"),
        "(shapes: {\"jawOpen\": [(target: \"mouthFunnel\", from: 0.0, to: 1.0)]})",
    )
    .unwrap();
    let mut world = world_with(&dir);
    let hero = named(&world, "Hero");
    assert!(face_play_performance(
        &mut world,
        hero,
        "line.facecap.ron",
        false
    ));
    for _ in 0..40 {
        step(&mut world);
    }
    assert!(
        morph(&world, hero, "mouthFunnel") > 0.9,
        "the map sent it to another shape",
    );
    assert!(
        morph(&world, hero, "jawOpen") < 0.01,
        "and not to the one it is named after: {}",
        morph(&world, hero, "jawOpen"),
    );

    // A manual weight beats both, and a negative one releases it.
    assert!(face_set_weight(&mut world, hero, "jawOpen", 0.25));
    step(&mut world);
    assert!(
        (morph(&world, hero, "mouthFunnel") - 0.25).abs() < 0.02,
        "the override reached the target the map drives: {}",
        morph(&world, hero, "mouthFunnel"),
    );
    assert!(!face_set_weight(&mut world, hero, "notAShape", 0.5));
    assert!(face_set_weight(&mut world, hero, "jawOpen", -1.0));
    step(&mut world);
    assert!(
        morph(&world, hero, "mouthFunnel") > 0.9,
        "and back to the clip"
    );

    // Stopping it leaves the face to its own devices.
    assert!(face_stop(&mut world, hero));
    assert_eq!(world.get::<FacePlayer>(hero).unwrap().performance(), None);
}

#[test]
fn blinking_is_the_same_on_two_runs_and_stops_while_a_performance_plays() {
    let closed = |world: &World, hero: Entity| morph(world, hero, "eyeBlinkLeft");
    let run = || -> Vec<f32> {
        let dir = scratch("blink");
        write_character(&dir, "");
        let mut world = world_with(&dir);
        let hero = named(&world, "Hero");
        (0..600)
            .map(|_| {
                step(&mut world);
                closed(&world, hero)
            })
            .collect()
    };
    let first = run();
    assert_eq!(first, run(), "the same scene blinks the same way twice");
    let peak = first.iter().copied().fold(0.0f32, f32::max);
    assert!(peak > 0.9, "the eyes close at some point: {peak}");
    assert!(
        first.iter().filter(|&&w| w > 0.5).count() * 5 < first.len(),
        "and are open most of the time",
    );

    // While a performance is playing it says what the eyes do, blinks and all.
    let dir = scratch("blink_off");
    write_character(&dir, "");
    std::fs::write(dir.join("line.facecap.ron"), jaw_open().to_ron()).unwrap();
    let mut world = world_with(&dir);
    let hero = named(&world, "Hero");
    assert!(face_play_performance(
        &mut world,
        hero,
        "line.facecap.ron",
        true
    ));
    for _ in 0..600 {
        step(&mut world);
        assert!(
            closed(&world, hero) < 1e-6,
            "the performance keeps its eyes open",
        );
    }
}

#[test]
fn the_face_on_the_wire_round_trips_within_a_six_bit_step() {
    let dir = scratch("wire");
    write_character(&dir, "");
    std::fs::write(dir.join("line.facecap.ron"), jaw_open().to_ron()).unwrap();
    let mut world = world_with(&dir);
    let hero = named(&world, "Hero");
    assert!(face_play_performance(
        &mut world,
        hero,
        "line.facecap.ron",
        false
    ));
    for _ in 0..40 {
        step(&mut world);
    }

    let registry = ackee_engine::replication::engine_registry();
    let face = registry
        .index_of("Face")
        .expect("the engine replicates faces");
    assert_eq!(
        registry.component(face).map(|c| c.fields().len()),
        Some(1),
        "one field: the weights",
    );
    let read = registry
        .read(&world, hero, face)
        .expect("the entity has a face");
    let ackee_engine::reflect::PropertyValue::Array(items) = &read[0] else {
        panic!("the weights are an array: {read:?}");
    };
    assert_eq!(items.len(), SHAPE_COUNT);

    // The value the server holds is already on the six-bit grid, so what a client is shown is
    // what the server is showing rather than a rounding of it.
    let sent = world.get::<FacePlayer>(hero).unwrap().wire_weights();
    let shown = world.get::<FacePlayer>(hero).unwrap().weights();
    for (shape, (sent, shown)) in sent.iter().zip(&shown).enumerate() {
        assert!(
            (sent - shown).abs() <= 1.0 / 63.0 + 1e-6,
            "shape {shape}: {sent} against {shown}",
        );
    }

    // And writing it back on a client puts the same weights on that client's face.
    let other = scratch("wire_client");
    write_character(&other, "");
    let mut client = world_with(&other);
    let client_hero = named(&client, "Hero");
    registry
        .write(&mut client, client_hero, face, 0, &read[0])
        .expect("the field writes");
    step(&mut client);
    for shape in 0..SHAPE_COUNT {
        let there = world.get::<FacePlayer>(hero).unwrap().weights()[shape];
        let here = client.get::<FacePlayer>(client_hero).unwrap().weights()[shape];
        assert!(
            (there - here).abs() <= 1.0 / 63.0 + 1e-6,
            "shape {shape}: {there} against {here}",
        );
    }
}

#[test]
fn a_character_with_no_shapes_has_no_face_to_play() {
    // A model with no morph targets: the animator is there, the face is not, and asking it to
    // do anything is refused rather than ignored.
    let dir = scratch("no_shapes");
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    model.morph_names.clear();
    model.morph_defaults.clear();
    for primitive in &mut model.primitives {
        primitive.mesh.morph_targets.clear();
    }
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    write_character(&dir, "");
    let mut world = world_with(&dir);
    let hero = named(&world, "Hero");
    assert!(world.get::<FacePlayer>(hero).is_none());
    assert!(!face_set_weight(&mut world, hero, "jawOpen", 1.0));
    assert!(!face_play_performance(
        &mut world,
        hero,
        "nothing.facecap.ron",
        false
    ));
    assert!(!face_stop(&mut world, hero));
    for _ in 0..10 {
        step(&mut world);
    }
}
