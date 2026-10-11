//! Phase 42 through the engine's own bridge (`ackee_engine::action_api::EngineActions`), rather
//! than the recording fake the script host's tests use.
//!
//! The probes' `Director` (Rust) and `CppDirector` (C++) make every ABI 1.28 call against a
//! character whose animation graph has an upper-body `anim.slot`: a sequence played, asked
//! after and stopped, a `.montage.ron` played from a section, jumped and stopped, and a property
//! clip played and stopped. Then the montage is followed through the graph tick by tick, the
//! graph's record of ended montages is shown to be bounded, and a property clip keys the
//! module's own field through the script host's reflection, the same tick by tick in both
//! languages, with a track naming a missing field skipped.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::action_api::EngineActions;
use ackee_engine::animation::Animator;
use ackee_engine::animation_graph::{MONTAGE_RESULTS_KEPT, update_animation_graphs};
use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::{FixedTime, math::Quat};
use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::property_animation::{PropertyAnimator, animate_properties, evaluate};
use ackee_engine::reflect::{PropertyValue, TypeDesc};
use ackee_engine::scene::format::SceneFile;
use ackee_engine::script_host::ActionApi;
use ackee_engine::script_host::ffi::{
    ACKEE_MONTAGE_COMPLETED, ACKEE_MONTAGE_INTERRUPTED, ACKEE_MONTAGE_PLAYING,
    ACKEE_MONTAGE_STOPPED, ACKEE_MONTAGE_UNKNOWN,
};

/// An idle that holds the left leg forward over a slot for the upper body below the chest.
const SLOT_GRAPH: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Idle"}),
                (id: 3, key: "anim.Slot", pos: (420.0, 120.0), pins: {"Slot": "UpperBody", "MaskRoot": "chest"}),
                (id: 4, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Pose"), to: (3, "Source")),
                (from: (3, "Pose"), to: (4, "Pose")),
            ],
        ),
    ],
)
"#;

const SCENE: &str = r#"(entities: [
    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
])"#;

/// The punch: a second long, no blends so a tick shows it whole, and the two sections the
/// probes name.
const PUNCH: &str = r#"(
    clip: "Punch",
    sections: [(name: "Second", time: 0.25), (name: "Finish", time: 0.75)],
    blend_in: 0.0,
    blend_out: 0.0,
)"#;

const INTRO: &str = r#"(length: 1.0)"#;

/// A clip that holds one joint at a constant rotation about X.
fn held(skeleton: &Skeleton, name: &str, joint: &str, degrees: f32) -> AnimationClip {
    AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: skeleton.joint_index(joint).expect("a joint of the figure"),
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![
                Quat::from_rotation_x(degrees.to_radians()),
                Quat::from_rotation_x(degrees.to_radians()),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    }
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The figure with its two clips, the graph, the montage, the sequence and a property clip
/// keying `component`'s `time` (and a field it has not got).
fn assets(test: &str, component: &str) -> PathBuf {
    let dir = support::scratch("action_api", test);
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("the figure is skinned");
    model.animations.extend([
        held(&skeleton, "Idle", "leftUpperLeg", 10.0),
        held(&skeleton, "Punch", "rightUpperArm", 70.0),
    ]);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    write(&dir, "hero.animgraph.ron", SLOT_GRAPH);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    write(&dir, "montages/punch.montage.ron", PUNCH);
    write(&dir, "cutscenes/intro.sequence.ron", INTRO);
    let clip = format!(
        r#"(tracks: [
            (component: "{component}", field: "time", keys: [
                (time: 0.0, value: 0.0, ease: Smooth), (time: 0.5, value: 2.0),
            ]),
            (component: "{component}", field: "nope", keys: [(time: 0.0, value: 1.0)]),
        ])"#
    );
    write(&dir, "clips/door.propclip.ron", &clip);
    dir
}

fn world_with(dir: &Path) -> World {
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    world.insert_resource(ackee_engine::engine_components::engine_components());
    world.insert_resource(GameAssets {
        root: dir.to_path_buf(),
        scene: dir.join("level.ron"),
        save_dir: dir.join("saves"),
    });
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

fn joint_angle(world: &World, entity: Entity, joint: &str) -> f32 {
    let animator = world.get::<Animator>(entity).expect("an animator");
    let index = animator.joint_index(joint).expect("a joint");
    let rotation = animator.skeleton().global_poses(&animator.final_pose())[index]
        .to_scale_rotation_translation()
        .1;
    let (axis, angle) = rotation.to_axis_angle();
    angle.to_degrees() * axis.x.signum()
}

/// What one language's run saw, to compare with the other's.
#[derive(Debug, PartialEq)]
struct Run {
    /// The keyed field, read back through the host after each tick.
    field: Vec<u32>,
}

fn run(module: &Path, director: &str, test: &str) -> Run {
    use PropertyValue::{Bool, F32, I32};
    let dir = assets(test, director);
    let mut world = world_with(&dir);
    let hero = support::named(&world, "Hero");
    let mut host = ScriptHost::new();
    host.load_module(&mut world, module)
        .unwrap_or_else(|e| panic!("{e}"));
    ackee_engine::action_api::install(&mut host);
    host.add_script(&mut world, hero, director).unwrap();

    // Every 1.28 call through the ABI, answered by the engine.
    host.call_function(&mut world, hero, director, "direct", &[])
        .unwrap_or_else(|e| panic!("{director}.direct: {e}"));
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, hero, director, name)
            .unwrap_or_else(|| panic!("{director}.{name}"))
    };
    let want = [
        ("sequence", I32(1)),
        ("time", F32(0.0)),
        ("missing", I32(0)),
        ("stopped", Bool(true)),
        ("stopped_again", Bool(false)),
        ("montage", I32(1)),
        ("state", I32(ACKEE_MONTAGE_PLAYING as i32)),
        ("jumped", Bool(true)),
        ("missed_jump", Bool(false)),
        ("montage_stopped", Bool(true)),
        ("clip_ok", Bool(true)),
        ("clip_stopped", Bool(true)),
    ];
    for (name, value) in want {
        assert_eq!(get(&host, &world, name), value, "{director}.{name}");
    }
    assert!(
        world
            .get::<PropertyAnimator>(hero)
            .is_some_and(|a| !a.playing),
        "the clip was put on the entity and stopped"
    );
    let actions = EngineActions;
    // The punch, stopped over a quarter of a second, ends as stopped.
    for _ in 0..20 {
        update_animation_graphs(&mut world);
    }
    assert_eq!(
        actions.montage_state(&world, hero, 1),
        ACKEE_MONTAGE_STOPPED
    );

    // A montage from its file plays into the slot over the idle: the arm punches, the leg
    // keeps the idle's angle, and it completes at the end of its clip.
    let punch = actions.montage_play(
        &mut world,
        hero,
        "UpperBody",
        "montages/punch.montage.ron",
        None,
    );
    assert_ne!(punch, 0);
    update_animation_graphs(&mut world);
    let (arm, leg) = (
        joint_angle(&world, hero, "rightUpperArm"),
        joint_angle(&world, hero, "leftUpperLeg"),
    );
    assert!((arm - 70.0).abs() < 0.5, "the arm punches: {arm}");
    assert!((leg - 10.0).abs() < 0.5, "the legs keep the idle: {leg}");
    assert_eq!(
        actions.montage_state(&world, hero, punch),
        ACKEE_MONTAGE_PLAYING
    );
    for _ in 0..65 {
        update_animation_graphs(&mut world);
    }
    assert_eq!(
        actions.montage_state(&world, hero, punch),
        ACKEE_MONTAGE_COMPLETED
    );
    let arm = joint_angle(&world, hero, "rightUpperArm");
    assert!(arm.abs() < 0.5, "and the arm is back: {arm}");

    // A second montage interrupts the first; the graph keeps only the last ends.
    let first = actions.montage_play(&mut world, hero, "UpperBody", "Punch", None);
    let mut last = first;
    for _ in 0..MONTAGE_RESULTS_KEPT + 6 {
        last = actions.montage_play(&mut world, hero, "UpperBody", "Punch", None);
    }
    assert_eq!(
        actions.montage_state(&world, hero, first),
        ACKEE_MONTAGE_UNKNOWN,
        "the oldest end is forgotten"
    );
    assert_eq!(
        actions.montage_state(&world, hero, last - 1),
        ACKEE_MONTAGE_INTERRUPTED
    );
    assert_eq!(
        actions.montage_state(&world, hero, last),
        ACKEE_MONTAGE_PLAYING
    );

    // A property clip keys the module's own field, read and written through the host's
    // reflection on the fixed tick; the track naming a field it has not got is skipped.
    assert!(actions.property_clip_play(&mut world, hero, "clips/door.propclip.ron"));
    let clip = world.get::<PropertyAnimator>(hero).unwrap().clip.clone();
    world.insert_resource(host);
    let mut field = Vec::new();
    for _ in 0..40 {
        animate_properties(&mut world);
        let host = world.resource::<ScriptHost>().unwrap();
        let animator = world.get::<PropertyAnimator>(hero).unwrap();
        let Some(PropertyValue::F32(want)) =
            evaluate(&clip.tracks[0], animator.time, &TypeDesc::F32)
        else {
            panic!()
        };
        let F32(got) = get(host, &world, "time") else {
            panic!()
        };
        assert_eq!(got, want, "{director}: tick {}", field.len() + 1);
        field.push(got.to_bits());
    }
    assert_eq!(f32::from_bits(*field.last().unwrap()), 2.0);
    assert_eq!(
        world.get::<PropertyAnimator>(hero).unwrap().skipped(),
        [1],
        "the missing field's track is skipped (with a warning), the other plays"
    );
    let mut host = world.remove_resource::<ScriptHost>().unwrap();
    host.unload_all(&mut world);
    Run { field }
}

#[test]
fn the_engines_actions_answer_rust_and_cpp_alike() {
    let rust = run(
        &support::rust_module_variant("probe_rust", "a"),
        "probe_rust.Director",
        "rust",
    );
    let probe_cpp = support::root().join("crates/ackee_script_host/test_modules/probe_cpp");
    let Some(cpp) = support::cpp_module_from(&probe_cpp, "cpp", "probe_cpp20") else {
        return;
    };
    let cpp = run(&cpp, "probe_cpp20.CppDirector", "cpp");
    assert_eq!(rust, cpp, "a keyed field reads the same on the same tick");
}
