//! The ABI 1.14 character scenario, run identically from the Rust and C++ probes.
//!
//! The host's character calls go through a [`CharacterApi`] the engine installs (see the trait's
//! own docs for why). [`EngineCharacters`] below is that implementation, written against
//! `ackee_engine`'s public gameplay functions; the engine is a dev-dependency here, which Cargo
//! allows because it is a cycle only in the test build.
//!
//! The character is `ackee_asset::test_human` written into a scratch asset directory as a
//! `.glb`, with a tiny `.animgraph.ron`, a detected `.rig.ron` and a `.character.ron` naming a
//! socket and a face — the same way `crates/ackee_engine/tests/animation_graphs.rs` and
//! `rigs.rs` author one. Everything is headless: none of this needs a GPU.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ackee_core::FixedTime;
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_engine::animation_graph::{self, ParameterValue};
use ackee_engine::characters::Character;
use ackee_engine::faces::{self, FacePlayer};
use ackee_engine::rigs;
use ackee_reflect::PropertyValue;
use ackee_render::MorphWeights;
use ackee_render::animation::Animator;
use ackee_scene::{GlobalTransform, Parent, Transform};
use ackee_script_host::{CharacterApi, CharacterParameter, ScriptHost};

/// The fixed step the whole scenario runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;

/// The engine's character systems behind the ABI 1.14 calls.
///
/// One thing the engine has no public helper for is a socket's world transform: `update_sockets`
/// works it out for the entities that hang off a skeleton and keeps nothing. It is computed here
/// the same way, from the animator's final pose (so a rig's correction and a ragdoll's read-back
/// are in it) and the entity's world matrix.
#[derive(Default)]
pub struct EngineCharacters {
    /// Morph target names by model file. The engine resolves them through its render asset
    /// cache, which is private, so they are read once through the importer and kept.
    morph_names: Mutex<HashMap<PathBuf, Arc<Vec<String>>>>,
}

impl std::fmt::Debug for EngineCharacters {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EngineCharacters")
    }
}

impl EngineCharacters {
    pub fn install(host: &mut ScriptHost) {
        host.set_character_api(Some(Box::new(Self::default())));
    }

    /// The index of a morph target of the entity's model, by name.
    fn morph_index(&self, world: &World, entity: Entity, name: &str) -> Option<usize> {
        let character = world.get::<Character>(entity)?;
        let path = character.asset_root.join(&character.model);
        let mut cache = self.morph_names.lock().unwrap_or_else(|e| e.into_inner());
        let names = match cache.get(&path) {
            Some(names) => names.clone(),
            None => {
                let names = Arc::new(
                    ackee_asset::load_gltf(&path)
                        .map(|model| model.morph_names)
                        .unwrap_or_default(),
                );
                cache.insert(path, names.clone());
                names
            }
        };
        names.iter().position(|n| n == name)
    }
}

/// The world matrix of an entity, as `ackee_engine::rigs` works it out.
fn world_matrix(world: &World, entity: Entity) -> Mat4 {
    let parented = world.get::<Parent>(entity).is_some();
    let transform = parented
        .then(|| world.get::<GlobalTransform>(entity).map(|global| global.0))
        .flatten()
        .or_else(|| world.get::<Transform>(entity).copied());
    transform
        .map(|t| Mat4::from_scale_rotation_translation(t.scale, t.rotation, t.translation))
        .unwrap_or(Mat4::IDENTITY)
}

fn to_engine(value: CharacterParameter) -> ParameterValue {
    match value {
        CharacterParameter::Bool(v) => ParameterValue::Bool(v),
        CharacterParameter::Int(v) => ParameterValue::Int(v),
        CharacterParameter::Float(v) => ParameterValue::Float(v),
        CharacterParameter::Vec2(v) => ParameterValue::Vec2(v),
        CharacterParameter::Vec3(v) => ParameterValue::Vec3(v),
        CharacterParameter::Text(v) => ParameterValue::Text(v),
    }
}

fn from_engine(value: ParameterValue) -> CharacterParameter {
    match value {
        ParameterValue::Bool(v) => CharacterParameter::Bool(v),
        ParameterValue::Int(v) => CharacterParameter::Int(v),
        ParameterValue::Float(v) => CharacterParameter::Float(v),
        ParameterValue::Vec2(v) => CharacterParameter::Vec2(v),
        ParameterValue::Vec3(v) => CharacterParameter::Vec3(v),
        ParameterValue::Text(v) => CharacterParameter::Text(v),
    }
}

impl CharacterApi for EngineCharacters {
    fn set_parameter(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        value: CharacterParameter,
    ) -> bool {
        animation_graph::set_parameter(world, entity, name, to_engine(value))
    }

    fn parameter(&self, world: &World, entity: Entity, name: &str) -> Option<CharacterParameter> {
        animation_graph::parameter(world, entity, name).map(from_engine)
    }

    fn play_graph(&self, world: &mut World, entity: Entity, path: &str) -> bool {
        animation_graph::play_graph(world, entity, path)
    }

    fn current_state(&self, world: &World, entity: Entity, machine: &str) -> Option<String> {
        animation_graph::current_state(world, entity, machine)
    }

    fn ik_set_target(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        rigs::ik_set_target(world, entity, chain, position, rotation, weight)
    }

    fn ik_clear_target(&self, world: &mut World, entity: Entity, chain: &str) -> bool {
        rigs::ik_clear_target(world, entity, chain)
    }

    fn ik_set_target_socket(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        other: Entity,
        socket: &str,
        weight: f32,
    ) -> bool {
        rigs::ik_set_target_socket(world, entity, chain, other, socket, weight)
    }

    fn look_at(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        target: Vec3,
        weight: f32,
    ) -> bool {
        rigs::look_at(world, entity, chain, target, weight)
    }

    fn clear_look_at(&self, world: &mut World, entity: Entity, chain: &str) -> bool {
        rigs::clear_look_at(world, entity, chain)
    }

    fn set_foot_placement(&self, world: &mut World, entity: Entity, enabled: bool) -> bool {
        rigs::set_foot_placement(world, entity, enabled)
    }

    fn socket_transform(&self, world: &World, entity: Entity, name: &str) -> Option<(Vec3, Quat)> {
        let animator = world.get::<Animator>(entity)?;
        let skeleton = animator.skeleton().clone();
        // A joint of the skeleton first, so a character that names a socket after one of its own
        // joints cannot change where something already hangs; then a socket its file names,
        // which is a joint and an offset in that joint's space.
        let (joint, offset) = match skeleton.joint_index(name) {
            Some(joint) => (joint, Mat4::IDENTITY),
            None => {
                let character = world.get::<Character>(entity)?;
                let socket = character.asset.sockets.iter().find(|s| s.name == name)?;
                let joint = skeleton.joint_index(&socket.joint)?;
                (
                    joint,
                    Mat4::from_rotation_translation(
                        Quat::from_array(socket.rotation).normalize(),
                        Vec3::from(socket.translation),
                    ),
                )
            }
        };
        let globals = skeleton.global_poses(&animator.final_pose());
        let matrix = globals.get(joint)?;
        let (_, rotation, translation) =
            (world_matrix(world, entity) * *matrix * offset).to_scale_rotation_translation();
        Some((translation, rotation))
    }

    fn set_morph_weight(&self, world: &mut World, entity: Entity, name: &str, weight: f32) -> bool {
        // A shape the face can hold goes on the face's manual layer, which is written after the
        // animation every step and so holds over a clip and a performance. Anything else is
        // written straight into the weights, where only a clip that drives that same target
        // could take it back.
        if world.get::<FacePlayer>(entity).is_some()
            && ackee_asset::face::arkit_index(name).is_some()
        {
            return faces::face_set_weight(world, entity, name, weight);
        }
        let Some(index) = self.morph_index(world, entity, name) else {
            return false;
        };
        match world
            .get_mut::<MorphWeights>(entity)
            .and_then(|weights| weights.weights.get_mut(index))
        {
            Some(slot) => {
                *slot = weight.max(0.0);
                true
            }
            None => false,
        }
    }

    fn morph_weight(&self, world: &World, entity: Entity, name: &str) -> f32 {
        let Some(index) = self.morph_index(world, entity, name) else {
            return 0.0;
        };
        world
            .get::<MorphWeights>(entity)
            .and_then(|weights| weights.weights.get(index).copied())
            .unwrap_or(0.0)
    }

    fn set_face_weight(&self, world: &mut World, entity: Entity, name: &str, weight: f32) -> bool {
        faces::face_set_weight(world, entity, name, weight)
    }

    fn play_face_performance(
        &self,
        world: &mut World,
        entity: Entity,
        path: &str,
        looping: bool,
    ) -> bool {
        faces::face_play_performance(world, entity, path, looping)
    }

    fn stop_face(&self, world: &mut World, entity: Entity) -> bool {
        faces::face_stop(world, entity)
    }

    fn set_variant(&self, world: &mut World, entity: Entity, name: &str) -> bool {
        ackee_engine::game::set_character_variant(world, entity, name)
    }
}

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
    // A socket on the right hand, and a face with no map (the figure's morph targets are the
    // fifty-two ARKit shapes, so the identity map drives each one by its own name).
    std::fs::write(
        dir.join("hero.character.ron"),
        "(model: \"models/human.glb\", \
          animation_graph: Some(\"hero.animgraph.ron\"), \
          rig: Some(\"hero.rig.ron\"), \
          face: Some(()), \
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
    EngineCharacters::install(host);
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
    let expected = EngineCharacters::default()
        .socket_transform(world, hero, "Grip")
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
    // No renderer here, so the variant cannot be built: the one character call that is not pure
    // simulation says so rather than pretending.
    assert!(
        !flag(host, world, "variant"),
        "{type_name}: a variant needs a renderer"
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
