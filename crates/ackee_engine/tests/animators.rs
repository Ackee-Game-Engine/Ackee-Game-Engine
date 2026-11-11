//! Phase 80 through the engine: notify states heard by gameplay on the same ticks in Rust and
//! C++ (80a), float curves and the animation debugger's record of a run (80a, 80e), a clip
//! library with another skeleton retargeted by a chain map (80b), a chooser table picking a
//! motion-matching database with a mirrored clip (80c), and linked layers and corrective
//! shapes (80f).
//!
//! The parity check is the probes' `Notifier` (Rust) and `CppNotifier` (C++20), each polling
//! the character's events through the ABI 1.14 calls once a fixed tick and writing down every
//! beginning and end with the tick it heard it on, while a state machine goes into an attack
//! and out of it twice -- once leaving a window open, which the machine's leaving closes. The
//! two logs must be equal to the byte, and equal to what the engine fired.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::animation::Animator;
use ackee_engine::animation_graph::{
    AnimationGraph, ParameterValue, animation_events, update_animation_graphs,
};
use ackee_engine::animators::{AnimationDebugger, AnimatorAssets, load_trace, write_trace};
use ackee_engine::asset::animation::{
    AnimationClip, Channel, Joint, JointPose, Keyframes, Skeleton,
};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::{FixedTime, math::Quat, math::Vec3};
use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::render::MorphWeights;
use ackee_engine::scene::character::CharacterAsset;
use ackee_engine::scene::format::SceneFile;

/// A machine that attacks while `attacking` holds, each state one clip.
const MACHINE: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [
        (name: "attacking", type: "bool"),
    ],
    state_machines: [
        (
            name: "Combat",
            entry: "Ready",
            states: [
                (name: "Ready", pose: "ReadyPose"),
                (name: "Attack", pose: "AttackPose"),
            ],
            transitions: [
                (from: "Ready", to: "Attack", condition: "Attacking", duration: 0.0),
                (from: "Attack", to: "Ready", condition: "NotAttacking", duration: 0.0),
            ],
        ),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.StateMachine", pos: (280.0, 120.0), settings: {"machine": "Combat"}),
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
            name: "ReadyPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Ready"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "AttackPose",
            outputs: [(name: "Pose", type: "pose")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Swing"}),
                (id: 3, key: "function.Return", pos: (560.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
        (
            name: "Attacking",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.attacking", pos: (160.0, 120.0)),
                (id: 3, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Value"), to: (3, "Result")),
            ],
        ),
        (
            name: "NotAttacking",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "self.get.attacking", pos: (160.0, 120.0)),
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

/// The swing's windows and its glow, and a layer that swaps the ready stance for a guard.
const HERO: &str = r#"(
    model: "models/human.glb",
    animation_graph: Some("hero.animgraph.ron"),
    notify_states: {
        "Swing": [
            (name: "Hit", begin: 0.2, end: 0.45),
            (name: "Trail", begin: 0.1, end: 0.9),
        ],
    },
    curves: {
        "Swing": [(name: "Glow", keys: [(time: 0.0, value: 0.0, mode: Linear), (time: 1.0, value: 1.0, mode: Linear)])],
    },
    layers: {
        "Guarded": {"Ready": "Guard"},
    },
    correctives: [
        (morph: "jawOpen", joint: "rightUpperArm", pose: (70.0, 0.0, 0.0), radius: 30.0),
    ],
)"#;

const SCENE: &str = r#"(entities: [
    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
])"#;

fn held(skeleton: &Skeleton, name: &str, joint: &str, degrees: f32) -> AnimationClip {
    AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: skeleton.joint_index(joint).expect("a joint of the figure"),
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![Quat::from_rotation_x(degrees.to_radians()); 2]),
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

/// The figure with a ready stance, a guard and a swing of the right arm.
fn assets(test: &str, character: &str, graph: &str) -> PathBuf {
    let dir = support::scratch("animators", test);
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("skinned");
    model.animations.extend([
        held(&skeleton, "Ready", "rightUpperArm", 10.0),
        held(&skeleton, "Guard", "rightUpperArm", 35.0),
        held(&skeleton, "Swing", "rightUpperArm", 70.0),
    ]);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    write(&dir, "hero.animgraph.ron", graph);
    write(&dir, "hero.character.ron", character);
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

fn attack(world: &mut World, hero: Entity, on: bool) {
    let graph = world.get_mut::<AnimationGraph>(hero).expect("a graph");
    assert!(graph.set("attacking", &ParameterValue::Bool(on)));
}

/// When the machine goes in and out of its attack: in at 10, out at 50 (the trail still
/// open), in at 80, out at 105 (the hit and the trail open).
fn attacking_on(tick: usize) -> Option<bool> {
    match tick {
        10 | 80 => Some(true),
        50 | 105 => Some(false),
        _ => None,
    }
}

/// What one language heard, and what the engine fired.
#[derive(Debug, PartialEq)]
struct Heard {
    ticks: i32,
    log: String,
    inside: i32,
    open: i32,
}

fn listen(module: &Path, component: &str, test: &str) -> (Heard, String, i32) {
    let dir = assets(test, HERO, MACHINE);
    let mut world = world_with(&dir);
    let hero = support::named(&world, "Hero");
    let mut host = ScriptHost::new();
    host.load_module(&mut world, module)
        .unwrap_or_else(|e| panic!("{e}"));
    ackee_engine::character_api::install(&mut host);
    host.add_script(&mut world, hero, component).unwrap();
    let mut fired = String::new();
    let mut ticks_inside = 0;
    for tick in 0..150 {
        if let Some(on) = attacking_on(tick) {
            attack(&mut world, hero, on);
        }
        update_animation_graphs(&mut world);
        for event in animation_events(&world, hero) {
            if event.name.ends_with(":tick") {
                ticks_inside += 1;
            } else if event.name.ends_with(":begin") || event.name.ends_with(":end") {
                fired.push_str(&format!("{} {};", tick + 1, event.name));
            }
        }
        host.call_function(&mut world, hero, component, "listen", &[])
            .unwrap_or_else(|e| panic!("{component}.listen: {e}"));
    }
    let get = |name: &str| {
        host.get_property(&world, hero, component, name)
            .unwrap_or_else(|| panic!("{component}.{name}"))
    };
    let (PropertyValue::I32(ticks), PropertyValue::String(log)) = (get("ticks"), get("log")) else {
        panic!()
    };
    let (PropertyValue::I32(inside), PropertyValue::I32(open)) = (get("inside"), get("open"))
    else {
        panic!()
    };
    host.unload_all(&mut world);
    (
        Heard {
            ticks,
            log,
            inside,
            open,
        },
        fired,
        ticks_inside,
    )
}

#[test]
fn notify_states_fire_on_the_same_ticks_in_rust_and_cpp() {
    let (rust, fired, inside) = listen(
        &support::rust_module_variant("probe_rust", "a"),
        "probe_rust.Notifier",
        "rust",
    );
    assert_eq!(
        rust.log, fired,
        "the module hears what the engine fired, on the tick it fired"
    );
    assert_eq!(rust.inside, inside);
    assert_eq!(rust.open, 0, "every window begun was ended");
    // Two attacks: each opens the trail and the hit; the first is left inside the trail
    // (0.67 s into the swing), the second inside both (0.42 s).
    for name in ["Hit:begin", "Hit:end", "Trail:begin", "Trail:end"] {
        assert_eq!(rust.log.matches(name).count(), 2, "{name} in {}", rust.log);
    }
    assert!(rust.log.contains("51 Trail:end"), "{}", rust.log);
    assert!(rust.log.contains("106 Hit:end") && rust.log.contains("106 Trail:end"));

    let probe_cpp = support::root().join("crates/ackee_script_host/test_modules/probe_cpp");
    let Some(cpp) = support::cpp_module_from(&probe_cpp, "cpp", "probe_cpp20") else {
        return;
    };
    let (cpp, cpp_fired, _) = listen(&cpp, "probe_cpp20.CppNotifier", "cpp");
    assert_eq!(cpp_fired, fired, "the engine fires the same either way");
    assert_eq!(
        rust, cpp,
        "notify states are heard on the same ticks in both languages"
    );
}

#[test]
fn curves_read_back_and_the_debugger_records_a_run_it_can_replay() {
    let dir = assets("debugger", HERO, MACHINE);
    let mut world = world_with(&dir);
    let hero = support::named(&world, "Hero");
    ackee_engine::animators::set_recording(&mut world, true);
    attack(&mut world, hero, true);
    for _ in 0..30 {
        update_animation_graphs(&mut world);
    }
    let graph = world.get::<AnimationGraph>(hero).unwrap();
    let glow = graph.curve("Glow").expect("the swing's curve");
    assert!(
        (glow - 0.5).abs() < 0.02,
        "half way through the swing: {glow}"
    );
    assert!(graph.curve("Nothing").is_none());

    let debugger = world.resource::<AnimationDebugger>().unwrap();
    assert_eq!(debugger.range(), Some((1, 30)));
    let last = &debugger.latest().unwrap().characters[0];
    assert_eq!(last.name, "Hero");
    assert_eq!(last.machines[0].machine, "Combat");
    assert_eq!(last.machines[0].state, "Attack");
    assert_eq!(last.machines[0].weights, [("Attack".to_owned(), 1.0)]);
    assert_eq!(last.clips[0].clip, "Swing");
    assert!(last.events.iter().any(|e| e == "Swing/Trail:tick"));
    assert_eq!(last.parameters["attacking"], "Bool(true)");
    let first = &debugger.frame(1).unwrap().characters[0];
    assert!(first.events.iter().any(|e| e == "Swing/Trail:begin") || first.clips[0].time < 0.1);

    // Written out and read back, it is the same run to scrub.
    let path = dir.join("run.animtrace");
    assert_eq!(write_trace(&world, &path).unwrap(), 30);
    let loaded = load_trace(&path).unwrap();
    assert_eq!(loaded.frames, debugger.frames);
    assert!(!loaded.recording);

    // Recording changes nothing a graph does.
    let mut quiet = world_with(&dir);
    let other = support::named(&quiet, "Hero");
    attack(&mut quiet, other, true);
    for _ in 0..30 {
        update_animation_graphs(&mut quiet);
    }
    let pose = |world: &World, entity: Entity| world.get::<Animator>(entity).unwrap().final_pose();
    assert_eq!(pose(&world, hero), pose(&quiet, other));
}

#[test]
fn a_linked_layer_swaps_a_clip_and_a_pose_drives_its_corrective_shape() {
    let dir = assets("layers", HERO, MACHINE);
    let mut world = world_with(&dir);
    let hero = support::named(&world, "Hero");
    let arm = |world: &World| {
        let animator = world.get::<Animator>(hero).unwrap();
        let index = animator.joint_index("rightUpperArm").unwrap();
        let (axis, angle) = animator.final_pose()[index].rotation.to_axis_angle();
        angle.to_degrees() * axis.x.signum()
    };
    let jaw = |world: &World| world.get::<MorphWeights>(hero).map(|w| w.weights.clone());
    update_animation_graphs(&mut world);
    assert!((arm(&world) - 10.0).abs() < 0.5, "ready: {}", arm(&world));
    {
        let graph = world.get_mut::<AnimationGraph>(hero).unwrap();
        assert!(graph.link_layer("Guarded"));
        assert!(!graph.link_layer("NoSuchLayer"));
    }
    update_animation_graphs(&mut world);
    assert!((arm(&world) - 35.0).abs() < 0.5, "guarded: {}", arm(&world));
    assert!(
        world
            .get_mut::<AnimationGraph>(hero)
            .unwrap()
            .unlink_layer("Guarded")
    );
    update_animation_graphs(&mut world);
    assert!((arm(&world) - 10.0).abs() < 0.5);

    // The swing raises the arm to 70 degrees, the corrective's pose: its shape is full.
    let before = jaw(&world).expect("the figure has morph targets");
    attack(&mut world, hero, true);
    update_animation_graphs(&mut world);
    let after = jaw(&world).unwrap();
    let changed: Vec<usize> = (0..after.len())
        .filter(|&i| after[i] != before[i])
        .collect();
    assert_eq!(changed.len(), 1, "one shape is driven");
    assert!(
        (after[changed[0]] - 1.0).abs() < 1e-4,
        "{}",
        after[changed[0]]
    );
}

#[test]
fn the_script_bridge_reads_curves_and_open_notify_states_and_links_layers() {
    use ackee_script_host::CharacterApi;
    let bridge = ackee_engine::character_api::EngineCharacters;
    let dir = assets("bridge", HERO, MACHINE);
    let mut world = world_with(&dir);
    let hero = support::named(&world, "Hero");
    let nobody = world.spawn_bundle((Transform::default(),));
    update_animation_graphs(&mut world);
    // Ready carries no curve and no window.
    assert_eq!(bridge.animation_curve(&world, hero, "Glow"), None);
    assert!(!bridge.animation_notify_active(&world, hero, "Trail"));

    attack(&mut world, hero, true);
    let mut trail_ticks = Vec::new();
    let mut hit_ticks = Vec::new();
    for tick in 1..=60 {
        update_animation_graphs(&mut world);
        if bridge.animation_notify_active(&world, hero, "Trail") {
            trail_ticks.push(tick);
        }
        if bridge.animation_notify_active(&world, hero, "Hit") {
            hit_ticks.push(tick);
        }
        // Open exactly while the engine's own events say so.
        let events = animation_events(&world, hero);
        let said = events
            .iter()
            .any(|e| e.name == "Trail:begin" || e.name == "Trail:tick")
            && !events.iter().any(|e| e.name == "Trail:end");
        assert_eq!(
            bridge.animation_notify_active(&world, hero, "Trail"),
            said,
            "tick {tick}"
        );
    }
    // The trail from 0.1 s to 0.9 s, the hit from 0.2 s to 0.45 s of the swing.
    assert!(
        trail_ticks.len() > 40 && trail_ticks.len() < 52,
        "{trail_ticks:?}"
    );
    assert!(
        hit_ticks.len() > 12 && hit_ticks.len() < 18,
        "{hit_ticks:?}"
    );
    assert!(hit_ticks.iter().all(|t| trail_ticks.contains(t)));
    let glow = bridge
        .animation_curve(&world, hero, "Glow")
        .expect("the swing's glow");
    let graph = world.get::<AnimationGraph>(hero).unwrap();
    assert_eq!(Some(glow), graph.curve("Glow"));
    assert_eq!(bridge.animation_curve(&world, hero, "Nothing"), None);
    assert_eq!(bridge.animation_curve(&world, nobody, "Glow"), None);
    assert!(!bridge.animation_notify_active(&world, nobody, "Trail"));

    // Layers: linked by name from the file, unlinked once.
    assert!(bridge.link_animation_layer(&mut world, hero, "Guarded"));
    assert!(!bridge.link_animation_layer(&mut world, hero, "NoSuchLayer"));
    assert!(!bridge.link_animation_layer(&mut world, nobody, "Guarded"));
    assert_eq!(
        world.get::<AnimationGraph>(hero).unwrap().linked_layers(),
        ["Guarded"]
    );
    assert!(bridge.unlink_animation_layer(&mut world, hero, "Guarded"));
    assert!(!bridge.unlink_animation_layer(&mut world, hero, "Guarded"));
}

// ----- Retargeting by chains (80b) ---------------------------------------------------

/// A pelvis, a spine forward, two legs and a tail, named `names`.
fn creature(names: [&str; 9], leg: f32) -> Skeleton {
    let joint = |name: &str, parent: Option<usize>, at: Vec3| Joint {
        name: name.into(),
        parent,
        rest: JointPose {
            translation: at,
            ..Default::default()
        },
    };
    Skeleton {
        joints: vec![
            joint(names[0], None, Vec3::new(0.0, leg, 0.0)),
            joint(names[1], Some(0), Vec3::new(0.0, 0.0, leg)),
            joint(names[2], Some(0), Vec3::new(0.2 * leg, 0.0, 0.0)),
            joint(names[3], Some(2), Vec3::new(0.0, -leg / 2.0, 0.0)),
            joint(names[4], Some(3), Vec3::new(0.0, -leg / 2.0, 0.0)),
            joint(names[5], Some(0), Vec3::new(-0.2 * leg, 0.0, 0.0)),
            joint(names[6], Some(5), Vec3::new(0.0, -leg / 2.0, 0.0)),
            joint(names[7], Some(6), Vec3::new(0.0, -leg / 2.0, 0.0)),
            joint(names[8], Some(0), Vec3::new(0.0, 0.0, -0.8 * leg)),
        ],
        ..Default::default()
    }
}

#[test]
fn a_library_with_another_skeleton_plays_through_the_chain_map() {
    let source = creature(
        [
            "pelvis", "spine", "thigh_l", "shin_l", "foot_l", "thigh_r", "shin_r", "foot_r", "tail",
        ],
        0.5,
    );
    let target = std::sync::Arc::new(creature(
        [
            "Hips", "Back", "LegL1", "LegL2", "LegL3", "LegR1", "LegR2", "LegR3", "Tail",
        ],
        0.8,
    ));
    let mut trot = held(&source, "Trot", "thigh_l", 30.0);
    trot.channels
        .push(held(&source, "", "tail", 20.0).channels.remove(0));
    let map = ackee_engine::anim::ChainMap::detect(&source, &target);
    assert_eq!(map.chains.len(), 4, "{map:?}");
    let animator = AnimatorAssets {
        chain_map: Some(map),
        ..Default::default()
    };
    let asset =
        CharacterAsset::parse("(model: \"m.glb\")", Path::new("wolf.character.ron")).unwrap();
    let set = ackee_engine::animation_graph::build_clip_set_with(
        target.clone(),
        std::sync::Arc::new(Vec::new()),
        0,
        &asset,
        &[(std::sync::Arc::new(source), std::sync::Arc::new(vec![trot]))],
        None,
        &animator,
    );
    let clip = set.clip("Trot").expect("the library's clip, retargeted");
    let mut pose = target.rest_pose();
    clip.sample(0.5, &mut pose);
    let angle = |q: Quat| {
        let (axis, angle) = q.to_axis_angle();
        angle.to_degrees() * axis.x.signum()
    };
    assert!(
        (angle(pose[2].rotation) - 30.0).abs() < 0.1,
        "the left leg swings"
    );
    let (axis, tail) = pose[8].rotation.to_axis_angle();
    assert!(
        (tail.to_degrees() - 20.0).abs() < 0.1 && axis.x > 0.99,
        "the tail lifts"
    );
    assert!(
        pose[5].rotation.angle_between(Quat::IDENTITY) < 1e-4,
        "the right leg stays"
    );
}

// ----- Choosers and databases (80c) -------------------------------------------------

const CHOOSING: &str = r#"(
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
                (id: 2, key: "anim.MotionMatchDatabase", pos: (240.0, 120.0), pins: {"Database": "moves.chooser.ron", "FromController": true}),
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
fn a_chooser_picks_the_database_by_a_parameter_and_mirrors_are_made() {
    let character = r#"(
        model: "models/human.glb",
        animation_graph: Some("hero.animgraph.ron"),
        motion_databases: ["stand.mmdb.ron", "fight.mmdb.ron", "moves.chooser.ron"],
    )"#;
    let dir = assets("chooser", character, CHOOSING);
    write(&dir, "stand.mmdb.ron", r#"(clips: [(clip: "Ready")])"#);
    write(
        &dir,
        "fight.mmdb.ron",
        r#"(clips: [(clip: "Swing", tags: ["armed"], mirror: true), (clip: "Guard")])"#,
    );
    write(
        &dir,
        "moves.chooser.ron",
        r#"(rows: [(when: [(parameter: "speed", compare: Greater, value: 1.0)], database: "fight.mmdb.ron", tags: ["armed"])], fallback: Some("stand.mmdb.ron"))"#,
    );
    let mut world = world_with(&dir);
    let hero = support::named(&world, "Hero");
    ackee_engine::animators::set_recording(&mut world, true);
    let arm = |world: &World| {
        let animator = world.get::<Animator>(hero).unwrap();
        let index = animator.joint_index("rightUpperArm").unwrap();
        let (axis, angle) = animator.final_pose()[index].rotation.to_axis_angle();
        angle.to_degrees() * axis.x.signum()
    };
    for _ in 0..5 {
        update_animation_graphs(&mut world);
    }
    assert!(
        (arm(&world) - 10.0).abs() < 0.5,
        "the fallback stands ready: {}",
        arm(&world)
    );
    world
        .get_mut::<AnimationGraph>(hero)
        .unwrap()
        .set("speed", &ParameterValue::Float(3.0));
    for _ in 0..5 {
        update_animation_graphs(&mut world);
    }
    // The armed rows only: the swing or its mirror, never the guard.
    let debugger = world.resource::<AnimationDebugger>().unwrap();
    let matched = &debugger.latest().unwrap().characters[0].matches[0];
    assert!(matched.clip.starts_with("Swing"), "{matched:?}");
    let searched = debugger
        .frames
        .iter()
        .rev()
        .flat_map(|f| f.characters[0].matches.iter())
        .find(|m| !m.candidates.is_empty())
        .expect("a search with its candidates");
    let names: Vec<&str> = searched
        .candidates
        .iter()
        .map(|c| c.clip.as_str())
        .collect();
    assert!(names.iter().all(|n| n.starts_with("Swing")), "{names:?}");

    // The mirrored copy the database asks for: the swing on the other arm.
    let asset = CharacterAsset::load(&dir.join("hero.character.ron")).unwrap();
    let animator = ackee_engine::animators::load_animator_assets(&asset, &dir);
    let model = ackee_engine::asset::load_gltf(dir.join("models/human.glb")).unwrap();
    let skeleton = model.skeleton.unwrap();
    let mirrored = ackee_engine::animators::mirrored_clips(&skeleton, &model.animations, &animator);
    assert_eq!(mirrored.len(), 1);
    assert_eq!(mirrored[0].name, "Swing.mirror");
    let mut pose = skeleton.rest_pose();
    mirrored[0].sample(0.5, &mut pose);
    let left = skeleton.joint_index("leftUpperArm").unwrap();
    let turned = skeleton.joints[left]
        .rest
        .rotation
        .angle_between(pose[left].rotation);
    assert!(
        (turned.to_degrees() - 70.0).abs() < 0.5,
        "{}",
        turned.to_degrees()
    );
}
