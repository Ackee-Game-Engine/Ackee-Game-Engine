//! Phase 65b's rig nodes as graph nodes: each of Full Body IK, Spline IK, Aim, Constraint and
//! Spring in an animation graph asset on a character, compiled and evaluated by the engine as
//! a game runs one, checked against what the node promises and against a fixed reference pose,
//! with the rig debugger recording what it did (Phase 65c). The Spring swings the figure's arm
//! while the figure is carried sideways, and two runs of it repeat to the bit.
//!
//! The figure is `ackee_asset::test_human`, holding one clip (`Idle`) that keeps the rest pose.
//! The reference poses were taken from these runs and are held to a tenth of a millimetre:
//! closer would be asking every CPU's `sin` and `acos` to agree to the last bit.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::animation::Animator;
use ackee_engine::animation_graph::{AnimationGraph, update_animation_graphs};
use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::{
    FixedTime,
    math::{Quat, Vec3},
};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::scene::format::SceneFile;

const SCENE: &str = r#"(entities: [
    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
])"#;

/// A graph whose output is `key` with `pins`, over the idle.
fn graph(key: &str, pins: &str) -> String {
    format!(
        r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (200.0, 120.0), pins: {{"Clip": "Idle"}}),
                (id: 3, key: "{key}", pos: (400.0, 120.0), pins: {{{pins}}}),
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
"#
    )
}

/// The figure with its idle, the graph and a character file, in a scratch directory.
fn assets(test: &str, graph: &str) -> PathBuf {
    let dir = support::scratch("rig_nodes", test);
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("the figure is skinned");
    let hips = skeleton.joint_index("hips").expect("hips");
    let rest = skeleton.joints[hips].rest.rotation;
    model.animations.push(AnimationClip {
        name: "Idle".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: hips,
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![rest, rest]),
            step: false,
        }],
        morph_channels: Vec::new(),
    });
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    std::fs::write(dir.join("hero.animgraph.ron"), graph).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"))",
    )
    .unwrap();
    dir
}

fn world_with(dir: &Path) -> (World, Entity) {
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, dir).unwrap();
    let hero = support::named(&world, "Hero");
    assert!(
        ackee_engine::rigs::record_rig(&mut world, hero, true),
        "the graph records"
    );
    (world, hero)
}

/// Every joint's model-space position in the graph's last pose.
fn positions(world: &World, hero: Entity) -> Vec<Vec3> {
    let animator = world.get::<Animator>(hero).expect("an animator");
    animator
        .skeleton()
        .global_poses(&animator.final_pose())
        .iter()
        .map(|m| m.to_scale_rotation_translation().2)
        .collect()
}

fn rotation(world: &World, hero: Entity, joint: &str) -> Quat {
    let animator = world.get::<Animator>(hero).expect("an animator");
    let index = animator.joint_index(joint).expect("a joint");
    animator.skeleton().global_poses(&animator.final_pose())[index]
        .to_scale_rotation_translation()
        .1
}

fn joint(world: &World, hero: Entity, name: &str) -> usize {
    world
        .get::<Animator>(hero)
        .and_then(|a| a.joint_index(name))
        .unwrap_or_else(|| panic!("no joint {name}"))
}

/// Runs the graph `ticks` fixed steps and gives the world.
fn run(test: &str, key: &str, pins: &str, ticks: usize) -> (World, Entity) {
    let dir = assets(test, &graph(key, pins));
    let (mut world, hero) = world_with(&dir);
    for _ in 0..ticks {
        update_animation_graphs(&mut world);
    }
    (world, hero)
}

/// The idle's pose, which every node corrects.
fn idle(test: &str) -> Vec<Vec3> {
    let (world, hero) = run(
        &format!("{test}_idle"),
        "anim.Slot",
        r#""Slot": "Nothing""#,
        2,
    );
    positions(&world, hero)
}

/// The joints each reference pose holds: the body's line and both arms.
const REFERENCE_JOINTS: [&str; 9] = [
    "hips",
    "chest",
    "head",
    "leftUpperArm",
    "leftLowerArm",
    "leftHand",
    "rightUpperArm",
    "rightLowerArm",
    "rightHand",
];

/// Holds the pose's [`REFERENCE_JOINTS`] to the reference, to a tenth of a millimetre.
fn matches_reference(world: &World, hero: Entity, reference: &[(&str, [f32; 3])]) {
    let at = positions(world, hero);
    assert_eq!(
        reference.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
        REFERENCE_JOINTS,
        "the reference names its joints; this pose has\n{}",
        REFERENCE_JOINTS
            .iter()
            .map(|name| {
                let p = at[joint(world, hero, name)];
                format!("    (\"{name}\", [{:.5}, {:.5}, {:.5}]),", p.x, p.y, p.z)
            })
            .collect::<Vec<_>>()
            .join("\n")
    );
    let mut wrong = Vec::new();
    for &(name, want) in reference {
        let got = at[joint(world, hero, name)];
        if got.distance(Vec3::from_array(want)) > 1e-4 {
            wrong.push(format!(
                "(\"{name}\", [{:.5}, {:.5}, {:.5}]) wanted {want:?}",
                got.x, got.y, got.z
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "off the reference pose:\n{}",
        wrong.join("\n")
    );
}

/// The step the rig debugger recorded for the graph's one rig node.
fn recorded(world: &World, hero: Entity, kind: &str) -> ackee_engine::anim::RigStep {
    let steps = world.get::<AnimationGraph>(hero).unwrap().rig_steps();
    assert_eq!(steps.len(), 1, "one rig node ran");
    let step = steps[0].clone();
    assert_eq!(step.kind, kind);
    assert_eq!(step.before.len(), step.after.len());
    step
}

#[test]
fn full_body_ik_reaches_the_hand_with_the_feet_pinned() {
    // In front of the right shoulder and below it, within the arm's reach.
    let target = Vec3::new(0.5, 1.3, 0.3);
    let (world, hero) = run(
        "full_body",
        "anim.FullBodyIk",
        r#""RightHand": [0.5, 1.3, 0.3], "RightHandWeight": 1.0, "PinFeet": true"#,
        2,
    );
    let at = positions(&world, hero);
    let rest = idle("full_body");
    let hand = joint(&world, hero, "rightHand");
    assert!(
        at[hand].distance(target) < 1e-3,
        "the hand is on the point: {}",
        at[hand]
    );
    for foot in ["leftFoot", "rightFoot"] {
        let foot = joint(&world, hero, foot);
        assert!(at[foot].distance(rest[foot]) < 1e-3, "a pinned foot stays");
    }
    let step = recorded(&world, hero, "Full Body IK");
    assert_eq!(step.effectors.len(), 1);
    assert!(step.effectors[0].0.distance(step.effectors[0].1) < 1e-3);
    matches_reference(&world, hero, FULL_BODY_REFERENCE);
}

#[test]
fn spline_ik_lays_the_arm_onto_the_target() {
    // 0.45 m from the shoulder, which the 0.54 m arm reaches with a bend.
    let target = Vec3::new(0.45, 1.2, 0.25);
    let (world, hero) = run(
        "spline",
        "anim.SplineIk",
        r#""Root": "rightUpperArm", "Tip": "rightHand", "Target": [0.45, 1.2, 0.25], "Weight": 1.0"#,
        2,
    );
    let at = positions(&world, hero);
    let rest = idle("spline");
    let chain: Vec<usize> = ["rightUpperArm", "rightLowerArm", "rightHand"]
        .iter()
        .map(|name| joint(&world, hero, name))
        .collect();
    assert!(
        at[chain[2]].distance(target) < 1e-3,
        "the tip is on the target: {}",
        at[chain[2]]
    );
    for pair in chain.windows(2) {
        let (now, then) = (
            at[pair[0]].distance(at[pair[1]]),
            rest[pair[0]].distance(rest[pair[1]]),
        );
        assert!((now - then).abs() < 1e-4, "bones keep their length");
    }
    assert!(
        at[chain[0]].distance(rest[chain[0]]) < 1e-5,
        "the root stays"
    );
    let step = recorded(&world, hero, "Spline IK");
    assert!(step.effectors[0].0.distance(target) < 1e-3);
    matches_reference(&world, hero, SPLINE_REFERENCE);
}

#[test]
fn aim_points_the_heads_forward_at_the_target() {
    let target = Vec3::new(0.8, 1.9, 1.5);
    let (world, hero) = run(
        "aim",
        "anim.Aim",
        r#""Joint": "head", "Axis": [0.0, 0.0, 1.0], "Target": [0.8, 1.9, 1.5], "Weight": 1.0"#,
        2,
    );
    let at = positions(&world, hero);
    let head = joint(&world, hero, "head");
    let facing = rotation(&world, hero, "head") * Vec3::Z;
    let wanted = (target - at[head]).normalize();
    assert!(
        facing.angle_between(wanted) < 1e-3,
        "{facing} against {wanted}"
    );
    let step = recorded(&world, hero, "Aim");
    assert_eq!(step.lines, [(at[head], target)]);
    matches_reference(&world, hero, AIM_REFERENCE);
}

#[test]
fn a_point_constraint_puts_one_hand_on_the_other() {
    let (world, hero) = run(
        "constraint",
        "anim.Constraint",
        r#""Kind": "Point", "Joint": "leftHand", "Target": "rightHand", "Weight": 1.0"#,
        2,
    );
    let at = positions(&world, hero);
    let (left, right) = (
        joint(&world, hero, "leftHand"),
        joint(&world, hero, "rightHand"),
    );
    assert!(at[left].distance(at[right]) < 1e-5);
    let rest = idle("constraint");
    assert!(at[right].distance(rest[right]) < 1e-6, "the target stays");
    let step = recorded(&world, hero, "Constraint");
    assert!(step.lines[0].0.distance(step.lines[0].1) < 1e-5);
    matches_reference(&world, hero, CONSTRAINT_REFERENCE);
}

/// The Spring's arm while the figure is carried sideways for a quarter of a second and set
/// down: every joint of the chain, every tick, as bits.
fn swing() -> Vec<Vec<[u32; 3]>> {
    let dir = assets(
        "spring",
        &graph(
            "anim.Spring",
            r#""Root": "leftUpperArm", "Tip": "leftHand", "Stiffness": 0.2, "Damping": 0.1, "Gravity": 9.81, "Weight": 1.0"#,
        ),
    );
    let (mut world, hero) = world_with(&dir);
    let chain: Vec<usize> = ["leftUpperArm", "leftLowerArm", "leftHand"]
        .iter()
        .map(|name| joint(&world, hero, name))
        .collect();
    let mut ticks = Vec::new();
    for tick in 0..45 {
        let x = 0.06 * (tick.min(15) as f32);
        world.get_mut::<Transform>(hero).unwrap().translation = Vec3::new(x, 0.0, 0.0);
        update_animation_graphs(&mut world);
        let at = positions(&world, hero);
        ticks.push(
            chain
                .iter()
                .map(|&j| at[j].to_array().map(f32::to_bits))
                .collect(),
        );
        if tick == 44 {
            let step = recorded(&world, hero, "Spring");
            assert_eq!(step.after.len(), at.len());
            matches_reference(&world, hero, SPRING_REFERENCE);
        }
    }
    ticks
}

#[test]
fn a_spring_swings_the_arm_and_repeats_to_the_bit() {
    let first = swing();
    let rest = idle("spring");
    let hand = |tick: &Vec<[u32; 3]>| Vec3::from_array(tick[2].map(f32::from_bits));
    let (world, hero) = run("spring_rest", "anim.Slot", r#""Slot": "Nothing""#, 1);
    let left_hand = rest[joint(&world, hero, "leftHand")];
    let swung = first
        .iter()
        .map(|tick| hand(tick).distance(left_hand))
        .fold(0.0_f32, f32::max);
    assert!(swung > 0.01, "the carried arm swings: {swung} m at most");
    assert_ne!(first[20], first[44], "and is still moving after the carry");
    assert_eq!(first, swing(), "two runs swing the same, to the bit");
}

// ----- The reference poses ---------------------------------------------------------------

/// The right hand on its point, the elbow bent out and down, and the body let down by under a
/// millimetre to reach it with the feet held.
const FULL_BODY_REFERENCE: &[(&str, [f32; 3])] = &[
    ("hips", [0.0, 0.94916, 0.0]),
    ("chest", [0.0, 1.19916, 0.0]),
    ("head", [0.0, 1.59916, 0.0]),
    ("leftUpperArm", [-0.17, 1.44916, 0.0]),
    ("leftLowerArm", [-0.45, 1.44916, 0.0]),
    ("leftHand", [-0.71, 1.44916, 0.0]),
    ("rightUpperArm", [0.17, 1.44916, 0.0]),
    ("rightLowerArm", [0.42764, 1.35517, 0.05644]),
    ("rightHand", [0.5, 1.3, 0.3]),
];
/// The right arm laid on its curve to the target, the rest of the body untouched.
const SPLINE_REFERENCE: &[(&str, [f32; 3])] = &[
    ("hips", [0.0, 0.95, 0.0]),
    ("chest", [0.0, 1.2, 0.0]),
    ("head", [0.0, 1.6, 0.0]),
    ("leftUpperArm", [-0.17, 1.45, 0.0]),
    ("leftLowerArm", [-0.45, 1.45, 0.0]),
    ("leftHand", [-0.71, 1.45, 0.0]),
    ("rightUpperArm", [0.17, 1.45, 0.0]),
    ("rightLowerArm", [0.43369, 1.38342, 0.06658]),
    ("rightHand", [0.45001, 1.19993, 0.25007]),
];
/// The head turns where it stands: the body is the idle's (the T-pose).
const AIM_REFERENCE: &[(&str, [f32; 3])] = &[
    ("hips", [0.0, 0.95, 0.0]),
    ("chest", [0.0, 1.2, 0.0]),
    ("head", [0.0, 1.6, 0.0]),
    ("leftUpperArm", [-0.17, 1.45, 0.0]),
    ("leftLowerArm", [-0.45, 1.45, 0.0]),
    ("leftHand", [-0.71, 1.45, 0.0]),
    ("rightUpperArm", [0.17, 1.45, 0.0]),
    ("rightLowerArm", [0.45, 1.45, 0.0]),
    ("rightHand", [0.71, 1.45, 0.0]),
];
/// The left hand on the right one, the arm that holds it otherwise as it was.
const CONSTRAINT_REFERENCE: &[(&str, [f32; 3])] = &[
    ("hips", [0.0, 0.95, 0.0]),
    ("chest", [0.0, 1.2, 0.0]),
    ("head", [0.0, 1.6, 0.0]),
    ("leftUpperArm", [-0.17, 1.45, 0.0]),
    ("leftLowerArm", [-0.45, 1.45, 0.0]),
    ("leftHand", [0.71, 1.45, 0.0]),
    ("rightUpperArm", [0.17, 1.45, 0.0]),
    ("rightLowerArm", [0.45, 1.45, 0.0]),
    ("rightHand", [0.71, 1.45, 0.0]),
];
/// Three quarters of a second after the carry: the left arm still hangs a little low.
const SPRING_REFERENCE: &[(&str, [f32; 3])] = &[
    ("hips", [0.0, 0.95, 0.0]),
    ("chest", [0.0, 1.2, 0.0]),
    ("head", [0.0, 1.6, 0.0]),
    ("leftUpperArm", [-0.17, 1.45, 0.0]),
    ("leftLowerArm", [-0.44979, 1.43908, 0.0]),
    ("leftHand", [-0.70896, 1.4184, 0.0]),
    ("rightUpperArm", [0.17, 1.45, 0.0]),
    ("rightLowerArm", [0.45, 1.45, 0.0]),
    ("rightHand", [0.71, 1.45, 0.0]),
];
