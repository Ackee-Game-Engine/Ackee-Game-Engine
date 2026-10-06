//! The ABI 1.14 character scenario, run identically from the Rust and C++ probes.
//!
//! The host's character calls go through a [`CharacterApi`](ackee_script_host::CharacterApi)
//! the engine installs (see the trait's own docs for why). That implementation is
//! [`ackee_engine::character_api::EngineCharacters`], which is what a real game gets, so this
//! scenario exercises the engine's own bridge rather than a copy of it; the engine is a
//! dev-dependency here, which Cargo allows because it is a cycle only in the test build.
//!
//! The character is `ackee_asset::test_human` written into a scratch asset directory as a
//! `.glb`, with a tiny `.animgraph.ron`, a detected `.rig.ron` and a `.character.ron` naming a
//! socket and a face — the same way `crates/ackee_engine/tests/animation_graphs.rs` and
//! `rigs.rs` author one. Everything is headless: none of this needs a GPU.

#![allow(dead_code)]

use std::path::Path;

use ackee_core::FixedTime;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_engine::animation_graph::{self, ParameterValue};
use ackee_engine::character_api;
use ackee_engine::characters;
use ackee_engine::faces;
use ackee_engine::rigs;
use ackee_reflect::PropertyValue;
use ackee_render::MorphWeights;
use ackee_script_host::ScriptHost;

/// The fixed step the whole scenario runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

// ----- The scenario ---------------------------------------------------------------------------

/// The graph the character plays: a two-state machine on a bool, plus a float and a text
/// parameter nothing reads, so that every type the ABI carries has a name to be set under.
const GRAPH: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [
        (name: "speed", type: "f32"),
        (name: "is_moving", type: "bool"),
        (name: "weapon", type: "string"),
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
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Stand"}),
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
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "March"}),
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
    ],
)
"#;

const SCENE: &str = r#"(entities: [
    (name: Some("Hero"), character: Some((asset: "hero.character.ron"))),
    (name: Some("Mate"), character: Some((asset: "hero.character.ron"))),
])"#;

/// Writes the figure, the graph, the rig and the character file into a scratch directory.
fn write_assets(dir: &Path) {
    use ackee_asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
    use ackee_asset::test_human::{TestHumanOptions, test_human};

    std::fs::create_dir_all(dir.join("models")).unwrap();
    let options = TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    };
    let mut model = test_human(options);
    let skeleton = model.skeleton.clone().expect("the figure is skinned");
    // Two clips held at different angles, so a test could tell the states apart by a joint.
    let held = |name: &str, joint: &str, degrees: f32| AnimationClip {
        name: name.into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: Skeleton::joint_index(&skeleton, joint).expect("a joint of the figure"),
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![
                Quat::from_rotation_x(degrees.to_radians()),
                Quat::from_rotation_x(degrees.to_radians()),
            ]),
            step: false,
        }],
        morph_channels: Vec::new(),
    };
    model.animations.push(held("Stand", "leftUpperLeg", 5.0));
    model.animations.push(held("March", "leftUpperLeg", 45.0));
    std::fs::write(
        dir.join("models/human.glb"),
        ackee_asset::export_glb(&model),
    )
    .unwrap();

    let rig = ackee_engine::anim::RigAsset::detect(&skeleton);
    std::fs::write(dir.join("hero.rig.ron"), rig.to_ron()).unwrap();
    std::fs::write(dir.join("hero.animgraph.ron"), GRAPH).unwrap();
    // A socket on the right hand, a face with no map (the figure's morph targets are the
    // fifty-two ARKit shapes, so the identity map drives each one by its own name), and a
    // footstep early in the March clip -- early enough that a handful of steps in the Move state
    // pass it, and far enough from the clip's end that a loop cannot reach it again.
    std::fs::write(
        dir.join("hero.character.ron"),
        "(model: \"models/human.glb\", \
          animation_graph: Some(\"hero.animgraph.ron\"), \
          rig: Some(\"hero.rig.ron\"), \
          face: Some(()), \
          events: {\"March\": [(time: 0.05, name: \"Footstep\")]}, \
          sockets: [(name: \"Grip\", joint: \"rightHand\", translation: (0.0, 0.1, 0.0))])",
    )
    .unwrap();
}

/// Spawns the scene into `world` with a fixed clock and nothing else: no renderer, no physics.
fn spawn(world: &mut World, dir: &Path) {
    use ackee_scene::format::SceneFile;
    let file = SceneFile::parse(SCENE, &dir.join("level.ron")).unwrap();
    world.insert_resource(FixedTime::default());
    ackee_engine::game::spawn_scene(world, &file, dir).unwrap();
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// One fixed step of the parts of the schedule this scenario needs, in the engine's own order:
/// the animators sample, the graphs run, the faces are written over them, then the rigs solve.
fn step(world: &mut World) {
    world.resource_mut::<FixedTime>().unwrap().begin_step();
    ackee_render::animation::update_animations_fixed(world, STEP);
    animation_graph::update_animation_graphs(world);
    faces::update_faces(world);
    rigs::update_rigs(world);
}

/// Drives a real character through every ABI 1.14 call from `type_name`, in whichever language
/// it is written, and checks what the engine did. Both probes must report the same numbers.
pub fn check_character(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let short = type_name.replace('.', "-");
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/abi-1-14")
        .join(&short);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_assets(&dir);

    spawn(world, &dir);
    character_api::install(host);
    let hero = named(world, "Hero");
    let mate = named(world, "Mate");
    host.add_script(world, hero, type_name).unwrap();

    // The animator needs a pose and the machine needs a tick before either can be read.
    step(world);

    let call = |host: &mut ScriptHost, world: &mut World, name: &str, args: &[PropertyValue]| {
        host.call_function(world, hero, type_name, name, args)
            .unwrap_or_else(|error| panic!("{type_name}.{name}: {error}"))
    };
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, hero, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    let float = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::F32(v) => v,
        other => panic!("expected f32 from {name}, got {other:?}"),
    };
    let flag = |host: &ScriptHost, world: &World, name: &str| {
        matches!(get(host, world, name), PropertyValue::Bool(true))
    };
    let count = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::I32(v) => v,
        other => panic!("expected an i32 from {name}, got {other:?}"),
    };
    let text = |host: &ScriptHost, world: &World, name: &str| match get(host, world, name) {
        PropertyValue::String(s) => s,
        other => panic!("expected a string from {name}, got {other:?}"),
    };

    call(host, world, "perform", &[]);

    // Graph parameters: set and read back through the tagged union, one type at a time.
    assert_eq!(float(host, world, "speed"), 3.5, "{type_name}: f32");
    assert!(flag(host, world, "moving"), "{type_name}: bool");
    assert_eq!(text(host, world, "weapon"), "Rifle", "{type_name}: text");
    assert_eq!(
        animation_graph::parameter(world, hero, "speed"),
        Some(ParameterValue::Float(3.5)),
        "{type_name}: the engine holds what the module set",
    );
    // The state read before `perform` set `is_moving`, so the machine was still in its entry
    // state; the transition is taken by the step below.
    assert_eq!(text(host, world, "state"), "Idle", "{type_name}: state");
    assert!(
        flag(host, world, "graph_swapped"),
        "{type_name}: play_animation_graph"
    );

    // Rigs.
    assert!(flag(host, world, "reached"), "{type_name}: ik_target");
    assert!(flag(host, world, "looked"), "{type_name}: look_at");
    assert!(flag(host, world, "feet"), "{type_name}: set_foot_placement");

    // The socket: the right hand's world position, which is not the origin and not the entity's.
    let socket = Vec3::new(
        float(host, world, "socket_x"),
        float(host, world, "socket_y"),
        float(host, world, "socket_z"),
    );
    let expected = characters::socket_transform(world, hero, "Grip")
        .expect("the character names a Grip socket");
    assert!(
        socket.distance(expected.0) < 1e-4,
        "{type_name}: socket at {socket}, engine says {}",
        expected.0
    );
    assert!(
        socket.y > 0.1,
        "{type_name}: the hand is above the ground, not at the origin"
    );
    assert!(
        (float(host, world, "socket_w") - expected.1.w).abs() < 1e-4,
        "{type_name}: socket rotation"
    );

    assert_eq!(
        float(host, world, "face"),
        1.0,
        "{type_name}: set_face_weight"
    );
    // The figure's outfits are Casual and Formal, and wearing one is simulation, so this run
    // answers the call although nothing is drawing: the probe asks for Formal and gets it.
    assert!(
        flag(host, world, "variant"),
        "{type_name}: set_character_variant wears a variant the model has"
    );
    assert!(
        flag(host, world, "missing_is_refused"),
        "{type_name}: every name nothing has was refused"
    );

    // A step, then read back what only shows afterwards.
    step(world);
    call(host, world, "observe", &[]);
    assert_eq!(
        float(host, world, "morph"),
        0.25,
        "{type_name}: the blendshape held through the step"
    );
    assert_eq!(
        text(host, world, "state"),
        "Move",
        "{type_name}: the machine took its transition once `is_moving` was set"
    );
    let blink = ackee_asset::face::arkit_index("eyeBlinkLeft").unwrap();
    assert_eq!(
        world.get::<MorphWeights>(hero).unwrap().weights[blink],
        0.8,
        "{type_name}: the face shape held over the blinking"
    );

    // Clip events. The machine is in Move now, so March is playing; its footstep is at 0.05s,
    // which is three steps in. The module polls once for each step, as a footstep handler would,
    // and must end up with exactly one however many steps it was offered the same list for.
    assert!(
        animation_graph::animation_events(world, hero).is_empty(),
        "{type_name}: the clip has not reached its footstep yet"
    );
    let mut engine_footsteps = 0;
    for _ in 0..30 {
        step(world);
        engine_footsteps += animation_graph::animation_events(world, hero)
            .iter()
            .filter(|event| event.name == "Footstep")
            .count();
        call(host, world, "watch", &[]);
    }
    assert_eq!(
        engine_footsteps, 1,
        "{type_name}: the engine fired the March footstep once"
    );
    assert_eq!(
        count(host, world, "footsteps"),
        1,
        "{type_name}: the module saw the footstep exactly once, not once a step"
    );
    assert_eq!(
        count(host, world, "footsteps_by_name"),
        1,
        "{type_name}: and `animation_event_fired` agreed with the list"
    );
    assert_eq!(
        text(host, world, "footstep_clip"),
        "March",
        "{type_name}: the event names the clip it came from"
    );
    // The character that has no module on it plays the same graph, so the events are per entity
    // rather than per world: the mate fired its own footstep and nobody read it.
    assert!(
        animation_graph::animation_events(world, mate).is_empty(),
        "{type_name}: the mate is still standing, so it has no footstep"
    );

    // The weather. It is the world's, not the character's, so the engine's own resource is
    // what the module moved and what it read back.
    call(host, world, "blow", &[]);
    let blowing = Vec3::new(
        float(host, world, "wind_x"),
        float(host, world, "wind_y"),
        float(host, world, "wind_z"),
    );
    assert_eq!(
        blowing,
        Vec3::new(-0.5, 0.0, 2.2),
        "{type_name}: set_wind blew and wind read it back"
    );
    assert_eq!(
        ackee_engine::simulation::wind(world),
        blowing,
        "{type_name}: and the engine's own wind is the one that moved"
    );
    assert!(
        flag(host, world, "wind_refused"),
        "{type_name}: a wind that is not finite was refused"
    );

    // A hand on the other character's socket, and a performance.
    assert_eq!(
        call(
            host,
            world,
            "hold",
            &[PropertyValue::Entity(mate.to_bits())]
        ),
        Some(PropertyValue::Bool(true)),
        "{type_name}: ik_target_socket"
    );
    // A short performance, written by the engine's own encoder so it is a file the loader
    // accepts rather than a guess at the format.
    use ackee_engine::anim::face::{FaceFrame, FacePerformance};
    let performance = FacePerformance {
        rate: 60.0,
        frames: vec![FaceFrame::default(); 4],
    };
    std::fs::write(dir.join("line.facecap.ron"), performance.to_ron()).unwrap();
    assert_eq!(
        call(
            host,
            world,
            "speak",
            &[PropertyValue::String("line.facecap.ron".into())]
        ),
        Some(PropertyValue::Bool(true)),
        "{type_name}: play_face_performance"
    );
    step(world);

    // And everything released again.
    call(host, world, "release", &[]);
    step(world);
    call(host, world, "observe", &[]);
    assert_eq!(
        float(host, world, "morph"),
        0.0,
        "{type_name}: a negative weight gave the blendshape back"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ----- ABI 1.24: feet that stay put ----------------------------------------------------------

/// What a module's run of the 1.24 calls left: its properties in name order (compared to the bit
/// between languages) and the features the engine holds on each foot afterwards.
#[derive(Debug, Clone, PartialEq)]
pub struct FeetRun {
    pub properties: Vec<(String, PropertyValue)>,
    pub features: [u32; 2],
}

/// The hero standing on a ground collider with foot placement on, so that a locked foot has
/// somewhere to plant.
const FEET_SCENE: &str = r#"(entities: [
    (name: Some("Ground"),
     transform: (translation: (0.0, -0.1, 0.0)),
     collider: Some((shape: Cuboid(half_extents: (3.0, 0.2, 3.0)))) ),
    (name: Some("Hero"), character: Some((asset: "hero.character.ron", foot_placement: true))),
])"#;

/// Drives a real character through every ABI 1.24 call from `type_name` (`Strider` or
/// `CppStrider`), and checks what the engine did: the switches set the features the module asked
/// for and refused the rest, and after a second of standing the left foot is pinned where the
/// engine says it is.
pub fn check_feet(host: &mut ScriptHost, world: &mut World, type_name: &str) -> FeetRun {
    use ackee_engine::physics::Physics;
    use ackee_scene::format::SceneFile;

    let short = type_name.replace('.', "-");
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/abi-1-24")
        .join(&short);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_assets(&dir);
    let file = SceneFile::parse(FEET_SCENE, &dir.join("level.ron")).unwrap();
    world.insert_resource(FixedTime::default());
    world.insert_resource(Physics::default());
    ackee_engine::game::spawn_scene(world, &file, &dir).unwrap();
    character_api::install(host);
    let hero = named(world, "Hero");
    host.add_script(world, hero, type_name).unwrap();
    let physics_step = |world: &mut World| {
        world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
        step(world);
    };
    physics_step(world);

    host.call_function(world, hero, type_name, "toggle", &[])
        .unwrap_or_else(|error| panic!("{type_name}.toggle: {error}"));
    let get = |host: &ScriptHost, world: &World, name: &str| {
        host.get_property(world, hero, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    for flag in [
        "has",
        "all_on",
        "stride_on",
        "lock_off",
        "refused",
        "missing",
    ] {
        assert_eq!(
            get(host, world, flag),
            PropertyValue::Bool(true),
            "{type_name}.{flag}"
        );
    }
    let all = rigs::FOOT_LOCK | rigs::FOOT_TOE_ROLL | rigs::FOOT_STRIDE_WARP;
    assert_eq!(get(host, world, "left_features"), PropertyValue::U32(all));
    assert_eq!(
        get(host, world, "right_features"),
        PropertyValue::U32(rigs::FOOT_TOE_ROLL)
    );
    let features = [
        rigs::foot_features(world, hero, "left_leg").unwrap(),
        rigs::foot_features(world, hero, "right_leg").unwrap(),
    ];
    assert_eq!(features, [all, rigs::FOOT_TOE_ROLL], "{type_name}");

    // A second of standing: the left foot plants and is pinned.
    for _ in 0..60 {
        physics_step(world);
    }
    host.call_function(world, hero, type_name, "observe", &[])
        .unwrap_or_else(|error| panic!("{type_name}.observe: {error}"));
    let report = rigs::foot_report(world, hero, "left_leg").unwrap();
    assert!(
        report.locked,
        "{type_name}: the engine pinned the left foot"
    );
    assert_eq!(get(host, world, "locked"), PropertyValue::Bool(true));
    for (name, value) in [
        ("pinned_x", report.pinned_at.x),
        ("pinned_y", report.pinned_at.y),
        ("pinned_z", report.pinned_at.z),
        ("roll", report.toe_roll),
        ("ratio", report.stride_ratio),
    ] {
        assert_eq!(
            get(host, world, name),
            PropertyValue::F32(value),
            "{type_name}.{name}"
        );
    }
    assert!(
        report.pinned_at.y > 0.1,
        "{type_name}: pinned above the ground"
    );

    let names = [
        "has",
        "all_on",
        "stride_on",
        "lock_off",
        "refused",
        "left_features",
        "right_features",
        "missing",
        "locked",
        "pinned_x",
        "pinned_y",
        "pinned_z",
        "roll",
        "ratio",
    ];
    FeetRun {
        properties: names
            .iter()
            .map(|name| (name.to_string(), get(host, world, name)))
            .collect(),
        features,
    }
}
