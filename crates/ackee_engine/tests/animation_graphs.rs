//! Animation graphs on a character: blend spaces that follow a parameter, state machines that
//! transition and fire notifies, clips borrowed from another skeleton, root motion, and the
//! determinism all of it has to have.
//!
//! The figure is `ackee_asset::test_human`, written into a scratch asset directory as a `.glb`
//! the way `tests/characters.rs` does it, with the clips each test needs added to it before it
//! is exported -- so the tests meet the model through the importer rather than through a
//! fixture in the repository. Everything here is headless: an animation graph is simulation,
//! and none of it needs a GPU.

use std::path::{Path, PathBuf};

use ackee_engine::animation::Animator;
use ackee_engine::animation_graph::{
    AnimationGraph, ParameterValue, animation_events, current_state, drain_animation_events,
    parameter, play_graph, set_parameter, update_animation_graphs,
};
use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::asset::{ModelData, export_glb};
use ackee_engine::core::{FixedTime, math::Quat, math::Vec3};
use ackee_engine::game::{GameReport, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::scene::format::SceneFile;

/// The fixed step every test runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/animation-graphs")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    dir
}

/// The figure, coarse (the tests count joints, not triangles).
fn human() -> ModelData {
    test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    })
}

/// A clip that holds one joint at a constant rotation about X, so a test can tell which clip a
/// pose came from by looking at that joint alone.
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

/// A clip that walks the root joint forward `metres` over its second, which is what root motion
/// takes out of the pose and gives to the entity.
fn travelling(skeleton: &Skeleton, name: &str, metres: f32) -> AnimationClip {
    let hips = skeleton.joint_index("hips").expect("the figure has hips");
    AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: hips,
            times: vec![0.0, 1.0],
            values: Keyframes::Translation(vec![
                Vec3::new(0.0, 0.95, 0.0),
                Vec3::new(0.0, 0.95, -metres),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    }
}

/// Writes the figure with `extra` clips added as `models/human.glb`.
fn write_human(dir: &Path, extra: impl Fn(&Skeleton) -> Vec<AnimationClip>) {
    let mut model = human();
    let skeleton = model.skeleton.clone().expect("the figure is skinned");
    model.animations.extend(extra(&skeleton));
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

/// A world with the scene spawned, a fixed clock, and nothing else: no renderer, no physics.
fn world_with(dir: &Path, scene: &str) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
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

/// The model-space rotation of a joint in the animator's final pose.
fn joint_rotation(world: &World, entity: Entity, joint: &str) -> Quat {
    let animator = world.get::<Animator>(entity).expect("an animator");
    let index = animator.joint_index(joint).expect("a joint");
    animator.skeleton().global_poses(&animator.final_pose())[index]
        .to_scale_rotation_translation()
        .1
}

/// One fixed step of the parts of the schedule these tests care about.
fn step(world: &mut World) {
    update_animation_graphs(world);
}

// ----- The graphs the tests play ---------------------------------------------------------

/// A blend space on `speed` between two clips, which is the shape of every locomotion graph.
const BLEND_SPACE: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [
        (name: "speed", type: "f32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.speed", pos: (0.0, 200.0)),
                (id: 3, key: "anim.BlendSpace1D", pos: (240.0, 120.0), settings: {"samples": [{"clip": "Stroll", "position": 1.0}, {"clip": "Sprint", "position": 5.0}]}),
                (id: 4, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "X")),
                (from: (3, "Pose"), to: (4, "Pose")),
            ],
        ),
    ],
)
"#;

/// A two-state machine driven by a bool, each state one clip.
const MACHINE: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [
        (name: "is_moving", type: "bool"),
    ],
    state_machines: [
        (
            name: "Locomotion",
            entry: "Idle",
            states: [
                (name: "Idle", pose: "IdlePose"),
                (name: "Move", pose: "MovePose"),
            ],
            transitions: [
                (from: "Idle", to: "Move", condition: "IsMoving", duration: 0.0),
                (from: "Move", to: "Idle", condition: "IsStill", duration: 0.0),
            ],
        ),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.StateMachine", pos: (280.0, 120.0), settings: {"machine": "Locomotion"}),
                (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
    ],
    functions: [
        (
            name: "IdlePose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Stroll"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "MovePose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Sprint"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "IsMoving",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.is_moving", pos: (160.0, 120.0)),
                (id: 3, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "Result")),
            ],
        ),
        (
            name: "IsStill",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.is_moving", pos: (160.0, 120.0)),
                (id: 3, key: "logic.Not", pos: (320.0, 120.0)),
                (id: 4, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "Value")),
                (from: (3, "Result"), to: (4, "Result")),
            ],
        ),
    ],
)
"#;

/// One clip, looping: what root motion and the determinism tests play.
const ONE_CLIP: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "March"}),
                (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
    ],
)
"#;

const SCENE: &str = r#"(entities: [
    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
])"#;

// ----- The tests -------------------------------------------------------------------------

#[test]
fn a_blend_space_follows_its_parameter_and_the_parameter_reads_back() {
    let dir = scratch("blend_space");
    write_human(&dir, |skeleton| {
        vec![
            held(skeleton, "Stroll", "leftUpperLeg", 10.0),
            held(skeleton, "Sprint", "leftUpperLeg", 60.0),
        ]
    });
    write(&dir, "hero.animgraph.ron", BLEND_SPACE);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    assert!(
        world.get::<AnimationGraph>(hero).is_some(),
        "the character's file names a graph, so the entity plays one",
    );

    let angle_of = |world: &World| {
        let (axis, angle) = joint_rotation(world, hero, "leftUpperLeg").to_axis_angle();
        angle.to_degrees() * axis.x.signum()
    };

    // At the lower sample it is the strolling clip, at the upper the sprinting one, and
    // between them it is between them.
    assert!(set_parameter(
        &mut world,
        hero,
        "speed",
        ParameterValue::Float(1.0)
    ));
    step(&mut world);
    let slow = angle_of(&world);
    assert!((slow - 10.0).abs() < 0.5, "{slow}");

    assert!(set_parameter(
        &mut world,
        hero,
        "speed",
        ParameterValue::Float(5.0)
    ));
    step(&mut world);
    let fast = angle_of(&world);
    assert!((fast - 60.0).abs() < 0.5, "{fast}");

    assert!(set_parameter(
        &mut world,
        hero,
        "speed",
        ParameterValue::Float(3.0)
    ));
    step(&mut world);
    let middling = angle_of(&world);
    assert!(
        middling > slow + 5.0 && middling < fast - 5.0,
        "halfway between the samples: {middling}",
    );

    // What was set reads back; what the graph has not got is refused rather than invented.
    assert_eq!(
        parameter(&world, hero, "speed"),
        Some(ParameterValue::Float(3.0))
    );
    assert!(!set_parameter(
        &mut world,
        hero,
        "gait",
        ParameterValue::Float(1.0)
    ));
    assert!(!set_parameter(
        &mut world,
        hero,
        "speed",
        ParameterValue::Bool(true)
    ));
    assert_eq!(parameter(&world, hero, "gait"), None);
}

#[test]
fn a_state_machine_transitions_on_a_variable_and_a_notify_fires_exactly_once() {
    let dir = scratch("state_machine");
    write_human(&dir, |skeleton| {
        vec![
            held(skeleton, "Stroll", "leftUpperLeg", 10.0),
            held(skeleton, "Sprint", "leftUpperLeg", 60.0),
        ]
    });
    write(&dir, "hero.animgraph.ron", MACHINE);
    // The sprint fires a footstep a third of a second in; the stroll fires nothing.
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"), \
         events: {\"Sprint\": [(time: 0.35, name: \"Footstep\")]})",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");

    // It starts in the entry state and stays there while nothing says otherwise.
    for _ in 0..10 {
        step(&mut world);
    }
    assert_eq!(
        current_state(&world, hero, "Locomotion").as_deref(),
        Some("Idle")
    );
    assert!(drain_animation_events(&mut world).is_empty());

    assert!(set_parameter(
        &mut world,
        hero,
        "is_moving",
        ParameterValue::Bool(true)
    ));
    step(&mut world);
    assert_eq!(
        current_state(&world, hero, "Locomotion").as_deref(),
        Some("Move")
    );

    // A second of Sprint, one frame at a time: the notify at 0.35s fires once, not once a
    // frame and not once for every tick it is behind.
    let mut footsteps = 0;
    for _ in 0..60 {
        step(&mut world);
        for event in drain_animation_events(&mut world) {
            assert_eq!(event.entity, hero);
            assert_eq!(event.clip, "Sprint");
            assert_eq!(event.name, "Footstep");
            footsteps += 1;
        }
    }
    assert_eq!(footsteps, 1, "once in the first pass of the clip");

    // And back again, which stops the clip and so stops the events.
    assert!(set_parameter(
        &mut world,
        hero,
        "is_moving",
        ParameterValue::Bool(false)
    ));
    step(&mut world);
    assert_eq!(
        current_state(&world, hero, "Locomotion").as_deref(),
        Some("Idle")
    );
    for _ in 0..60 {
        step(&mut world);
        assert!(drain_animation_events(&mut world).is_empty());
    }
    // A machine the graph has not got has no state to report.
    assert_eq!(current_state(&world, hero, "Nowhere"), None);
}

/// What gameplay polls: a notify stays on the entity until that entity's graph is evaluated
/// again, so a component reads it whether it runs before or after the graphs in the fixed step,
/// and reading it takes it from nobody.
#[test]
fn a_notify_stays_on_the_entity_until_the_graph_is_evaluated_again() {
    let dir = scratch("notify_polling");
    write_human(&dir, |skeleton| {
        vec![
            held(skeleton, "Stroll", "leftUpperLeg", 10.0),
            held(skeleton, "Sprint", "leftUpperLeg", 60.0),
        ]
    });
    write(&dir, "hero.animgraph.ron", MACHINE);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"), \
         events: {\"Sprint\": [(time: 0.05, name: \"Footstep\")]})",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");

    // Standing still fires nothing, and an entity that is not a character has no list at all.
    step(&mut world);
    assert!(animation_events(&world, hero).is_empty());
    let nobody = world.spawn_bundle(Transform::default());
    assert!(animation_events(&world, nobody).is_empty());

    assert!(set_parameter(
        &mut world,
        hero,
        "is_moving",
        ParameterValue::Bool(true)
    ));

    // Step until the footstep at 0.05s is passed; it is offered by exactly one evaluation.
    let mut steps_with_a_footstep = 0;
    let mut when = 0;
    for tick in 1..=30 {
        step(&mut world);
        let events = animation_events(&world, hero);
        if events.iter().any(|event| event.name == "Footstep") {
            steps_with_a_footstep += 1;
            when = tick;
        }
    }
    assert_eq!(
        steps_with_a_footstep, 1,
        "one evaluation offered the footstep, and the next replaced it"
    );
    assert!(when > 1, "the clip had to run before it reached the moment");

    // Read the step it was offered on again, twice: polling takes nothing away, which is what
    // lets two components on the same entity both hear the same footstep.
    let dir = scratch("notify_polling_reread");
    write_human(&dir, |skeleton| {
        vec![
            held(skeleton, "Stroll", "leftUpperLeg", 10.0),
            held(skeleton, "Sprint", "leftUpperLeg", 60.0),
        ]
    });
    write(&dir, "hero.animgraph.ron", MACHINE);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"), \
         events: {\"Sprint\": [(time: 0.05, name: \"Footstep\")]})",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    assert!(set_parameter(
        &mut world,
        hero,
        "is_moving",
        ParameterValue::Bool(true)
    ));
    for _ in 0..when {
        step(&mut world);
    }
    let first: Vec<(String, String)> = animation_events(&world, hero)
        .iter()
        .map(|event| (event.clip.to_string(), event.name.clone()))
        .collect();
    assert_eq!(first, [("Sprint".to_owned(), "Footstep".to_owned())]);
    let second: Vec<(String, String)> = animation_events(&world, hero)
        .iter()
        .map(|event| (event.clip.to_string(), event.name.clone()))
        .collect();
    assert_eq!(first, second, "reading them does not consume them");
}

#[test]
fn a_clip_from_another_skeleton_plays_through_retargeting() {
    let dir = scratch("retarget");
    write_human(&dir, |_| Vec::new());
    // A library rigged the way Mixamo names things -- the names only; none of its data is
    // here, and none of it could be: the skeleton is generated from the figure's own rest
    // pose with the joints renamed.
    let mut library = human();
    let skeleton = library.skeleton.as_mut().expect("the figure is skinned");
    for joint in &mut skeleton.joints {
        joint.name = format!("mixamorig:{}", mixamo_name(&joint.name));
    }
    let renamed = skeleton.clone();
    library.animations = vec![held(&renamed, "Salute", "mixamorig:LeftArm", -70.0)];
    std::fs::write(dir.join("models/library.glb"), export_glb(&library)).unwrap();

    write(
        &dir,
        "hero.animgraph.ron",
        &ONE_CLIP.replace("March", "Salute"),
    );
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animations: [\"models/library.glb\"], \
         animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    step(&mut world);

    // The arm the library raised is the arm the figure raises, to within a degree of where
    // the same rotation on the figure's own skeleton would have put it.
    let played = joint_rotation(&world, hero, "leftUpperArm");
    let model = human();
    let own = model.skeleton.expect("skinned");
    let rest = own.global_poses(&own.rest_pose());
    let index = own.joint_index("leftUpperArm").unwrap();
    let wanted = Quat::from_rotation_x((-70.0f32).to_radians())
        * rest[index].to_scale_rotation_translation().1;
    let bone = |q: Quat| q * Vec3::Y;
    let apart = bone(played).angle_between(bone(wanted)).to_degrees();
    assert!(apart < 1.0, "the bone points within a degree: {apart}");
}

/// The figure's joint names in Mixamo's spelling, for the retargeting test's library.
fn mixamo_name(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in name.chars() {
        if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    // Mixamo's own spellings for the four joints whose names differ from the canonical ones.
    out.replace("UpperLeg", "UpLeg")
        .replace("LowerLeg", "Leg")
        .replace("UpperArm", "Arm")
        .replace("LowerArm", "ForeArm")
}

#[test]
fn root_motion_moves_the_entity_the_distance_the_clip_travels() {
    let dir = scratch("root_motion");
    write_human(&dir, |skeleton| vec![travelling(skeleton, "March", 2.0)]);
    write(&dir, "hero.animgraph.ron", ONE_CLIP);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"), root_motion: true)",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    let start = world.get::<Transform>(hero).unwrap().translation;

    // Two whole passes of a clip that travels two metres a second, across the loop point.
    for _ in 0..120 {
        step(&mut world);
    }
    let moved = world.get::<Transform>(hero).unwrap().translation - start;
    assert!(
        (moved.z + 4.0).abs() < 0.05,
        "two passes of two metres, over the loop: {moved}",
    );
    assert!(moved.x.abs() < 1e-3 && moved.y.abs() < 1e-3, "{moved}");

    // And the pose stands where the clip started, rather than walking away from the entity.
    let animator = world.get::<Animator>(hero).unwrap();
    let hips = animator.joint_index("hips").unwrap();
    let local = animator.final_pose()[hips].translation;
    assert!(local.z.abs() < 1e-3, "the travel left the pose: {local}");
}

#[test]
fn root_motion_is_off_unless_the_character_asks_for_it() {
    let dir = scratch("no_root_motion");
    write_human(&dir, |skeleton| vec![travelling(skeleton, "March", 2.0)]);
    write(&dir, "hero.animgraph.ron", ONE_CLIP);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    let start = world.get::<Transform>(hero).unwrap().translation;
    for _ in 0..120 {
        step(&mut world);
    }
    assert_eq!(world.get::<Transform>(hero).unwrap().translation, start);
}

#[test]
fn two_runs_and_two_thread_counts_produce_the_same_poses() {
    let run = || -> GameReport {
        let dir = scratch("determinism");
        write_human(&dir, |skeleton| {
            vec![
                held(skeleton, "Stroll", "leftUpperLeg", 10.0),
                held(skeleton, "Sprint", "leftUpperLeg", 60.0),
            ]
        });
        write(&dir, "hero.animgraph.ron", BLEND_SPACE);
        write(
            &dir,
            "hero.character.ron",
            "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
        );
        let mut world = world_with(&dir, SCENE);
        let hero = named(&world, "Hero");
        for tick in 0..90 {
            // A parameter that moves, so the blend space is doing something every step.
            let speed = 1.0 + (tick as f32 * 0.05) % 4.0;
            set_parameter(&mut world, hero, "speed", ParameterValue::Float(speed));
            step(&mut world);
        }
        GameReport::capture(&world)
    };
    let first = run();
    assert_eq!(first.poses.len(), 1, "the named character is hashed");
    assert_eq!(first, run(), "twice in one process");
    assert!(
        first.to_json().contains("\"poses\""),
        "and the hashes are in the report: {}",
        first.to_json()
    );

    // The same thing again in a process with one worker. `ackee_core::tasks` reads
    // `ACKEE_THREADS` once per process, so this re-runs the test binary rather than setting
    // the variable here, which is how the physics and script determinism tests do it.
    if std::env::var_os("ACKEE_POSE_CHILD").is_some() {
        println!("POSES {}", first.to_json().replace('\n', " "));
        return;
    }
    let binary = std::env::current_exe().expect("this test binary");
    for threads in ["1", "4"] {
        let output = std::process::Command::new(&binary)
            .args([
                "two_runs_and_two_thread_counts_produce_the_same_poses",
                "--exact",
                "--nocapture",
            ])
            .env("ACKEE_POSE_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .expect("the test binary runs");
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text
            .lines()
            .find(|line| line.starts_with("POSES "))
            .unwrap_or_default();
        assert_eq!(
            line.trim_start_matches("POSES ").trim(),
            first.to_json().replace('\n', " ").trim(),
            "with ACKEE_THREADS={threads}",
        );
    }
}

#[test]
fn a_graph_can_be_swapped_while_it_plays() {
    let dir = scratch("swap");
    write_human(&dir, |skeleton| {
        vec![
            held(skeleton, "Stroll", "leftUpperLeg", 10.0),
            held(skeleton, "Sprint", "leftUpperLeg", 60.0),
        ]
    });
    write(&dir, "hero.animgraph.ron", BLEND_SPACE);
    write(&dir, "other.animgraph.ron", MACHINE);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    step(&mut world);
    assert_eq!(current_state(&world, hero, "Locomotion"), None);

    assert!(play_graph(&mut world, hero, "other.animgraph.ron"));
    step(&mut world);
    assert_eq!(
        current_state(&world, hero, "Locomotion").as_deref(),
        Some("Idle"),
        "the new graph's machine is running",
    );
    // Playing the graph that is already playing is a no-op that still succeeds, and a graph
    // that is not there is refused and leaves the one that is.
    assert!(play_graph(&mut world, hero, "other.animgraph.ron"));
    assert!(!play_graph(&mut world, hero, "missing.animgraph.ron"));
    step(&mut world);
    assert_eq!(
        current_state(&world, hero, "Locomotion").as_deref(),
        Some("Idle")
    );
}

#[test]
fn a_character_with_no_graph_is_left_exactly_as_it_was() {
    let dir = scratch("untouched");
    write_human(&dir, |_| Vec::new());
    write(&dir, "hero.character.ron", "(model: \"models/human.glb\")");
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    assert!(world.get::<AnimationGraph>(hero).is_none());
    let animator = world.get::<Animator>(hero).expect("an animator");
    assert!(
        !animator.has_graph_pose(),
        "nothing stands in for the clip layers",
    );
    assert_eq!(
        animator.current(),
        Some("Walk"),
        "the first clip, as before"
    );

    let before = GameReport::capture(&world);
    // The report has no `poses` section at all, so a report written before this milestone
    // reads the same.
    assert!(before.poses.is_empty());
    assert!(!before.to_json().contains("poses"), "{}", before.to_json());

    for _ in 0..30 {
        step(&mut world);
    }
    assert_eq!(GameReport::capture(&world), before, "nothing moved");
    assert!(drain_animation_events(&mut world).is_empty());
}

/// The fixed step is what everything here is stepped by, and it is the engine's own.
#[test]
fn the_fixed_step_is_the_only_clock() {
    assert!((FixedTime::default().step_secs() - STEP).abs() < 1e-6);
}

// ----- Phase 35: inertialization, sync markers, motion matching --------------------------

/// The leg's angle about X in degrees, which tells the clips here apart.
fn leg_angle(world: &World, hero: Entity) -> f32 {
    let (axis, angle) = joint_rotation(world, hero, "leftUpperLeg").to_axis_angle();
    angle.to_degrees() * axis.x.signum()
}

#[test]
fn an_inertialized_transition_leaves_smoothly_and_settles_where_a_cross_fade_does() {
    let run = |blend: &str| -> Vec<f32> {
        let dir = scratch(&format!("inertialize_{blend}"));
        write_human(&dir, |skeleton| {
            vec![
                held(skeleton, "Stroll", "leftUpperLeg", 10.0),
                held(skeleton, "Sprint", "leftUpperLeg", 60.0),
            ]
        });
        let graph = MACHINE.replace("duration: 0.0)", &format!("duration: 0.3, blend: {blend})"));
        write(&dir, "hero.animgraph.ron", &graph);
        write(
            &dir,
            "hero.character.ron",
            "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
        );
        let mut world = world_with(&dir, SCENE);
        let hero = named(&world, "Hero");
        let mut angles = Vec::new();
        for tick in 0..60 {
            if tick == 10 {
                set_parameter(&mut world, hero, "is_moving", ParameterValue::Bool(true));
            }
            step(&mut world);
            angles.push(leg_angle(&world, hero));
        }
        angles
    };
    let faded = run("cross_fade");
    let inertialized = run("inertialize");
    // Before, on the tick it fires (which shows the pose being left), and once the 0.3 s are
    // over, the two agree to the bit.
    for tick in (0..=10).chain(30..60) {
        assert_eq!(faded[tick], inertialized[tick], "tick {tick}");
    }
    assert!((inertialized[59] - 60.0).abs() < 0.5);
    // In between, the inertialization moves from one clip to the other without a jump: no
    // tick moves the leg more than a sixth of the way.
    for tick in 10..30 {
        let step = (inertialized[tick + 1] - inertialized[tick]).abs();
        assert!(step < 50.0 / 6.0, "tick {tick}: {step} degrees");
    }
    assert!(inertialized[20] > 10.5 && inertialized[20] < 59.5);
}

#[test]
fn sync_markers_from_the_character_reach_the_clips_and_feet_find_their_own() {
    use ackee_engine::animation_graph::build_clip_set;
    use ackee_engine::scene::character::CharacterAsset;
    use std::sync::Arc;

    let mut model = human();
    let skeleton = Arc::new(model.skeleton.clone().expect("the figure is skinned"));
    // A stride: each upper leg swings forward and back, half a cycle apart, and each knee
    // bends as its leg swings through, lifting the foot.
    let swing = |name: &str, offset: f32, knee: bool| {
        let joint = skeleton.joint_index(name).unwrap();
        let times: Vec<f32> = (0..=32).map(|i| i as f32 / 32.0).collect();
        Channel {
            joint,
            values: Keyframes::Rotation(
                times
                    .iter()
                    .map(|t| {
                        let phase = (t + offset) * std::f32::consts::TAU;
                        if knee {
                            Quat::from_rotation_x(1.2 * phase.sin().max(0.0))
                        } else {
                            Quat::from_rotation_x(0.4 * phase.cos())
                        }
                    })
                    .collect(),
            ),
            times,
            step: false,
        }
    };
    model.animations.push(AnimationClip {
        name: "Stride".into(),
        duration: 1.0,
        channels: vec![
            swing("leftUpperLeg", 0.0, false),
            swing("rightUpperLeg", 0.5, false),
            swing("leftLowerLeg", 0.0, true),
            swing("rightLowerLeg", 0.5, true),
        ],
        morph_channels: Vec::new(),
    });
    model
        .animations
        .push(held(&skeleton, "Stroll", "leftUpperLeg", 10.0));
    let clips = Arc::new(model.animations.clone());
    let asset = CharacterAsset::parse(
        "(model: \"m.glb\", sync_markers: {\"Stroll\": [(time: 0.1, name: \"LeftFoot\"), \
         (time: 0.6, name: \"RightFoot\")]}, foot_sync_markers: true)",
        Path::new("hero.character.ron"),
    )
    .unwrap();
    let set = build_clip_set(skeleton.clone(), clips.clone(), 0, &asset, &[], None);
    // What the file says, as it says it.
    let stroll = set.markers("Stroll").expect("the file's markers");
    assert_eq!(stroll.names(), ["LeftFoot", "RightFoot"]);
    assert!((stroll.time_at(0.0) - 0.1).abs() < 1e-6);
    // What the feet say, for the clip the file says nothing about.
    let stride = set.markers("Stride").expect("found from the feet");
    assert_eq!(stride.names(), ["LeftFoot", "RightFoot"]);

    // Neither without asking.
    let plain =
        CharacterAsset::parse("(model: \"m.glb\")", Path::new("hero.character.ron")).unwrap();
    let set = build_clip_set(skeleton, clips, 0, &plain, &[], None);
    assert!(set.markers("Stroll").is_none() && set.markers("Stride").is_none());
}

/// A motion-matching node over three of the character's clips, following the entity. (The
/// figure has clips of its own too -- a walk on the spot, a face talking -- which a node listing
/// nothing would search as well.)
const MATCHING: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.MotionMatch", pos: (240.0, 120.0), settings: {"clips": ["March", "Stand", {"clip": "Start", "looping": false}]}, pins: {"FromController": true}),
                (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
    ],
)
"#;

#[test]
fn motion_matching_follows_the_entity_gameplay_moves() {
    // Marching travels two metres a second; standing travels nowhere; starting gets from one
    // to the other over a second and does not loop. Each holds an arm at its own angle, which
    // the features do not look at and the test does.
    let dir = scratch("motion_matching");
    write_human(&dir, |skeleton| {
        let arm = |degrees: f32| {
            held(skeleton, "", "leftUpperArm", degrees)
                .channels
                .remove(0)
        };
        let mut march = travelling(skeleton, "March", 2.0);
        march.channels.push(arm(0.0));
        let hips = skeleton.joint_index("hips").unwrap();
        let times: Vec<f32> = (0..=30).map(|i| i as f32 / 30.0).collect();
        let start = AnimationClip {
            name: "Start".into(),
            duration: 1.0,
            channels: vec![
                Channel {
                    joint: hips,
                    values: Keyframes::Translation(
                        times.iter().map(|t| Vec3::new(0.0, 0.95, -t * t)).collect(),
                    ),
                    times,
                    step: false,
                },
                arm(20.0),
            ],
            morph_channels: Vec::new(),
        };
        vec![march, start, held(skeleton, "Stand", "leftUpperArm", 40.0)]
    });
    write(&dir, "hero.animgraph.ron", MATCHING);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    let arm = |world: &World| {
        let (axis, angle) = joint_rotation(world, hero, "leftUpperArm").to_axis_angle();
        angle.to_degrees() * axis.x.signum()
    };

    // Standing still, it stands.
    for _ in 0..20 {
        step(&mut world);
    }
    assert!((arm(&world) - 40.0).abs() < 0.5, "{}", arm(&world));

    // Moved forward (-Z) at two metres a second by gameplay, it starts, then marches.
    let mut started = false;
    for _ in 0..150 {
        world.get_mut::<Transform>(hero).unwrap().translation.z -= 2.0 * STEP;
        step(&mut world);
        started |= (arm(&world) - 20.0).abs() < 0.5;
    }
    assert!(started, "it went through the start");
    assert!(arm(&world).abs() < 0.5, "{}", arm(&world));
    // In place: the clips' travel is not in the pose.
    let animator = world.get::<Animator>(hero).unwrap();
    let hips = animator.joint_index("hips").unwrap();
    assert!(animator.final_pose()[hips].translation.z.abs() < 1e-3);
}

// ----- ABI 1.51: warping to a target, and the motion-matching choice -------------------------

/// A marching hero (root motion on), its scene and its world.
fn marcher(test: &str) -> (World, Entity) {
    let dir = scratch(test);
    write_human(&dir, |skeleton| vec![travelling(skeleton, "March", 2.0)]);
    write(&dir, "hero.animgraph.ron", ONE_CLIP);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"), root_motion: true)",
    );
    let world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    (world, hero)
}

#[test]
fn root_motion_warped_to_a_target_lands_on_it_when_its_time_runs_out() {
    use ackee_engine::animation_graph::{clear_warp, set_warp_target};
    let run = |test: &str| {
        let (mut world, hero) = marcher(test);
        let start = world.get::<Transform>(hero).unwrap().translation;
        // A march goes 2 m a second ahead (-Z); the target is 1 m to the side and 3 m ahead,
        // to be reached in 0.75 s: turned and stretched onto it.
        let target = start + Vec3::new(1.0, 0.0, -3.0);
        assert!(set_warp_target(&mut world, hero, "Vault", target, 0.75));
        // Refused: an empty name, a target not finite, no time.
        assert!(!set_warp_target(&mut world, hero, "", target, 1.0));
        assert!(!set_warp_target(&mut world, hero, "Ledge", Vec3::NAN, 1.0));
        assert!(!set_warp_target(&mut world, hero, "Ledge", target, 0.0));
        let mut path = Vec::new();
        for _ in 0..45 {
            step(&mut world);
            path.push(world.get::<Transform>(hero).unwrap().translation);
        }
        let landed = *path.last().unwrap();
        assert!(landed.distance(target) < 1e-3, "{landed} {target}");
        assert!(
            world
                .get::<AnimationGraph>(hero)
                .unwrap()
                .warps()
                .is_empty(),
            "the warp ends when it arrives"
        );
        // From there the march is the clips' own again: 2 m a second straight ahead.
        for _ in 0..30 {
            step(&mut world);
        }
        let after = world.get::<Transform>(hero).unwrap().translation;
        assert!(
            (after - landed - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-3,
            "{after}"
        );
        // The facing is the clips' (they do not turn), whatever the warp did.
        assert_eq!(
            world.get::<Transform>(hero).unwrap().rotation,
            Quat::IDENTITY
        );
        // Clearing: a name not set is refused; a cleared warp moves nothing.
        assert!(!clear_warp(&mut world, hero, "Vault"));
        assert!(set_warp_target(&mut world, hero, "Vault", after, 2.0));
        assert!(clear_warp(&mut world, hero, "Vault"));
        step(&mut world);
        let cleared = world.get::<Transform>(hero).unwrap().translation;
        assert!((cleared - after - Vec3::new(0.0, 0.0, -2.0 * STEP)).length() < 1e-4);
        path
    };
    // The same on every run, to the bit.
    assert_eq!(run("warp_a"), run("warp_b"));

    // A character whose root motion is off is not warped.
    let (mut world, hero) = marcher("warp_off");
    world.get_mut::<AnimationGraph>(hero).unwrap().root_motion = false;
    assert!(!set_warp_target(&mut world, hero, "Vault", Vec3::ZERO, 1.0));
}

#[test]
fn two_warps_run_one_after_another_and_one_set_again_moves_its_target() {
    use ackee_engine::animation_graph::set_warp_target;
    let (mut world, hero) = marcher("warp_two");
    let start = world.get::<Transform>(hero).unwrap().translation;
    let first = start + Vec3::new(0.0, 0.0, -0.5);
    let second = first + Vec3::new(-0.5, 0.0, -1.5);
    assert!(set_warp_target(
        &mut world,
        hero,
        "Step",
        start + Vec3::new(0.0, 0.0, -9.0),
        0.5
    ));
    assert!(set_warp_target(&mut world, hero, "Land", second, 0.5));
    // Set again, the first moves its target and keeps its place.
    assert!(set_warp_target(&mut world, hero, "Step", first, 0.5));
    let names: Vec<String> = world
        .get::<AnimationGraph>(hero)
        .unwrap()
        .warps()
        .iter()
        .map(|w| w.name.clone())
        .collect();
    assert_eq!(names, ["Step", "Land"]);
    for _ in 0..30 {
        step(&mut world);
    }
    let at = world.get::<Transform>(hero).unwrap().translation;
    assert!(at.distance(first) < 1e-3, "{at}");
    for _ in 0..30 {
        step(&mut world);
    }
    let at = world.get::<Transform>(hero).unwrap().translation;
    assert!(at.distance(second) < 1e-3, "{at}");
}

#[test]
fn the_script_bridge_warps_and_reads_the_motion_matching_choice() {
    use ackee_script_host::CharacterApi;
    let bridge = ackee_engine::character_api::EngineCharacters;
    let (mut world, hero) = marcher("warp_bridge");
    let start = world.get::<Transform>(hero).unwrap().translation;
    let target = (start + Vec3::new(0.0, 0.0, -1.0)).to_array();
    assert!(bridge.set_warp_target(&mut world, hero, "Vault", target, 0.25));
    for _ in 0..15 {
        step(&mut world);
    }
    let at = world.get::<Transform>(hero).unwrap().translation;
    assert!(at.distance(Vec3::from_array(target)) < 1e-3, "{at}");
    assert!(
        !bridge.clear_warp(&mut world, hero, "Vault"),
        "it ended when it arrived"
    );
    // A graph with no motion-matching node has no choice to tell.
    assert!(bridge.motion_match_state(&mut world, hero).is_none());
    step(&mut world);
    assert!(bridge.motion_match_state(&mut world, hero).is_none());

    // A motion-matching graph: the first ask starts the record, the next tick answers.
    let dir = scratch("match_bridge");
    write_human(&dir, |skeleton| {
        vec![
            travelling(skeleton, "March", 2.0),
            held(skeleton, "Stand", "leftUpperArm", 40.0),
            held(skeleton, "Start", "leftUpperArm", 20.0),
        ]
    });
    write(&dir, "hero.animgraph.ron", MATCHING);
    write(
        &dir,
        "hero.character.ron",
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    );
    let mut world = world_with(&dir, SCENE);
    let hero = named(&world, "Hero");
    step(&mut world);
    assert!(
        bridge.motion_match_state(&mut world, hero).is_none(),
        "nothing was recorded yet"
    );
    step(&mut world);
    let first = bridge
        .motion_match_state(&mut world, hero)
        .expect("a choice");
    assert!(
        ["March", "Stand", "Start"].contains(&first.clip.as_str()),
        "{first:?}"
    );
    for _ in 0..20 {
        step(&mut world);
    }
    let still = bridge
        .motion_match_state(&mut world, hero)
        .expect("a choice");
    assert_eq!(still.clip, "Stand", "standing still, it stands: {still:?}");
    assert!(still.time >= 0.0 && still.cost >= 0.0);
    // The choice is the record's: a searching tick has a cost, and the same run repeats it.
    let mut searched = false;
    for _ in 0..30 {
        step(&mut world);
        let choice = bridge.motion_match_state(&mut world, hero).unwrap();
        searched |= choice.searched;
        if !choice.searched {
            assert_eq!(choice.cost, 0.0);
        }
    }
    assert!(searched, "it searched now and then");
}
