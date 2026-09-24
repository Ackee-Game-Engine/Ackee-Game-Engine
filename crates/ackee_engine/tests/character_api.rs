//! The bridge the ABI 1.14 character calls go through, in a game built the way a real one is.
//!
//! `ackee_script_host` cannot call the engine (the dependency runs the other way), so its
//! character calls go through a `CharacterApi` the engine installs on the host. The host's own
//! tests cover what the calls do; what is covered here is that a game which never mentions the
//! bridge has one -- a world built from [`GamePlugin`] alone, with no renderer, as
//! `ackee run --simulate` builds one.
//!
//! The character is `ackee_asset::test_human` written into a scratch asset directory, with a
//! small animation graph, a detected rig and a character file naming a socket, the same way the
//! other character tests author one. Nothing here needs a GPU.

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::anim::RigAsset;
use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes, Skeleton};
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::characters::{Character, MorphNames, socket_transform};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::prelude::*;
use ackee_engine::script_host::{CharacterApi, CharacterParameter, ScriptHost};

/// A two-state machine on a bool, plus a float nothing reads, so there is a parameter of a
/// known type to set through the bridge and read back through the engine.
const GRAPH: &str = r#"(
    version: 1,
    kind: Animation,
    variables: [
        (name: "speed", type: "f32"),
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
])"#;

/// A scratch asset directory with the figure, its graph, its rig, its character file and a
/// scene that spawns it.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/character-api")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();

    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("the figure is skinned");
    // Two clips held at different angles, so the two states are told apart by a joint.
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
        ackee_engine::asset::export_glb(&model),
    )
    .unwrap();

    std::fs::write(
        dir.join("hero.rig.ron"),
        RigAsset::detect(&skeleton).to_ron(),
    )
    .unwrap();
    std::fs::write(dir.join("hero.animgraph.ron"), GRAPH).unwrap();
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
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    dir
}

/// The game a player would get for `dir`, without a window: the engine's own plugin, its own
/// startup, its own schedule. Nothing here mentions scripts or characters.
fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// Runs `call` against the world's script host exactly as an ABI 1.14 call does: through
/// whatever `CharacterApi` the host has, with no test knowing which one that is.
fn through_host<T>(
    world: &mut World,
    call: impl FnOnce(&dyn CharacterApi, &mut World) -> T,
) -> Option<T> {
    world.resource_scope::<ScriptHost, _>(|world, host| {
        let api = host.character_api()?;
        Some(call(api, world))
    })
}

/// A game built the ordinary way has a host, and that host can reach the character systems.
/// Without this a scene's scripts call into a host that politely answers `false` to everything
/// Phase 20 added.
#[test]
fn a_game_built_the_ordinary_way_can_reach_its_characters() {
    let dir = assets("installed");
    let game = game(&dir);
    let host = game
        .world()
        .resource::<ScriptHost>()
        .expect("the engine's plugin puts a host in the world");
    assert!(
        host.character_api().is_some(),
        "the engine installed the character bridge"
    );
}

/// A parameter set through the bridge is the parameter the engine's graph holds, and the state
/// machine takes its transition on it: the call reached the simulation, not a copy of it.
#[test]
fn a_parameter_set_through_the_host_reaches_the_graph() {
    let dir = assets("parameter");
    let mut game = game(&dir);
    game.step().unwrap();
    let hero = named(game.world(), "Hero");

    let set = through_host(game.world_mut(), |api, world| {
        api.set_parameter(world, hero, "speed", CharacterParameter::Float(3.5))
    });
    assert_eq!(set, Some(true), "the graph has a `speed` parameter");
    assert_eq!(
        ackee_engine::animation_graph::parameter(game.world(), hero, "speed"),
        Some(ackee_engine::animation_graph::ParameterValue::Float(3.5)),
        "the engine holds what the call set",
    );

    let read = through_host(game.world_mut(), |api, world| {
        api.parameter(world, hero, "speed")
    });
    assert_eq!(read, Some(Some(CharacterParameter::Float(3.5))));

    through_host(game.world_mut(), |api, world| {
        assert!(api.set_parameter(world, hero, "is_moving", CharacterParameter::Bool(true)));
    });
    game.step().unwrap();
    let state = through_host(game.world_mut(), |api, world| {
        api.current_state(world, hero, "Locomotion")
    });
    assert_eq!(
        state,
        Some(Some("Move".to_owned())),
        "the machine ran on what the call set",
    );
}

/// A socket read through the bridge is the engine's own answer, and it is a real place on the
/// figure rather than the entity's origin.
#[test]
fn a_socket_read_through_the_host_is_the_engines_own_answer() {
    let dir = assets("socket");
    let mut game = game(&dir);
    game.step().unwrap();
    let hero = named(game.world(), "Hero");

    let through = through_host(game.world_mut(), |api, world| {
        api.socket_transform(world, hero, "Grip")
    })
    .flatten()
    .expect("the character names a Grip socket");
    let engine = socket_transform(game.world(), hero, "Grip").expect("the engine finds it too");
    assert_eq!(through, engine);
    assert!(
        through.0.y > 0.1,
        "the hand is above the ground, not at the origin: {}",
        through.0
    );
    assert_eq!(
        through_host(game.world_mut(), |api, world| api.socket_transform(
            world,
            hero,
            "NoSuchSocket"
        )),
        Some(None),
        "a name the figure has not got is refused",
    );
}

/// Wearing a variant is simulation: with no renderer in the world the call still answers on the
/// model's own variants and the character records the one it has on, so a `--simulate` run and a
/// windowed one agree about what everybody is wearing.
#[test]
fn a_variant_worn_with_no_renderer_is_recorded_on_the_character() {
    let dir = assets("variant");
    let mut game = game(&dir);
    game.step().unwrap();
    let hero = named(game.world(), "Hero");
    assert!(
        game.world().resource::<Renderer>().is_none(),
        "this game is drawing nothing"
    );

    let worn = through_host(game.world_mut(), |api, world| {
        api.set_variant(world, hero, "Formal")
    });
    assert_eq!(
        worn,
        Some(true),
        "the figure's outfits are Casual and Formal"
    );
    assert_eq!(
        game.world()
            .get::<Character>(hero)
            .and_then(|c| c.variant.clone()),
        Some("Formal".to_owned()),
        "the character is wearing it",
    );
    assert_eq!(
        through_host(game.world_mut(), |api, world| api
            .set_variant(world, hero, "Winter")),
        Some(false),
        "a variant the model has not got is refused, renderer or no renderer",
    );
}

/// A clip's notify reaches gameplay through the bridge, which is the only way a script or a
/// graph can hear one: the engine publishes animation events to engine-side subscribers, and
/// polling these two calls is what a C++, Rust or graph component does instead.
///
/// The fixed steps are taken here rather than left to `Simulation::step`, whose frame runs as
/// many of them as the clock asks for: an event stands for one evaluation, so a test that cannot
/// say how many evaluations happened cannot say what it should see.
#[test]
fn a_clip_notify_is_polled_through_the_host() {
    let dir = assets("notify");
    let mut game = game(&dir);
    game.step().unwrap();
    let hero = named(game.world(), "Hero");

    /// One fixed step of the graphs, as the engine's schedule takes one.
    fn fixed_step(world: &mut World) {
        if let Some(time) = world.resource_mut::<ackee_engine::core::FixedTime>() {
            time.begin_step();
        }
        ackee_engine::animation_graph::update_animation_graphs(world);
    }

    assert_eq!(
        through_host(game.world_mut(), |api, world| api
            .animation_event_count(world, hero)),
        Some(0),
        "standing still fires nothing",
    );

    through_host(game.world_mut(), |api, world| {
        assert!(api.set_parameter(world, hero, "is_moving", CharacterParameter::Bool(true)));
    });

    // March's footstep is at 0.05s. Poll after every step, as a component's fixed tick would.
    let mut seen = Vec::new();
    for _ in 0..30 {
        fixed_step(game.world_mut());
        let count = through_host(game.world_mut(), |api, world| {
            api.animation_event_count(world, hero)
        })
        .unwrap_or(0);
        for index in 0..count {
            let event = through_host(game.world_mut(), |api, world| {
                api.animation_event(world, hero, index)
            })
            .flatten();
            seen.push(event.expect("an index the count offered has an event"));
        }
    }
    assert_eq!(
        seen,
        [("March".to_owned(), "Footstep".to_owned())],
        "the footstep came through once, naming the clip it belongs to",
    );

    // An index past the end has no event, and neither has an entity with no graph.
    let count = through_host(game.world_mut(), |api, world| {
        api.animation_event_count(world, hero)
    })
    .unwrap_or(0);
    assert_eq!(
        through_host(game.world_mut(), |api, world| api
            .animation_event(world, hero, count))
        .flatten(),
        None,
    );
    let nobody = game.world_mut().spawn_bundle(Transform::default());
    assert_eq!(
        through_host(game.world_mut(), |api, world| api
            .animation_event_count(world, nobody)),
        Some(0),
        "an entity that is not a character has no events",
    );
}

/// The model's shape names go on the entity at spawn, so a blendshape read by name finds its
/// slot in a world where nothing has uploaded the mesh and the render asset cache is the only
/// other place those names live.
#[test]
fn a_blendshape_is_read_by_name_headless() {
    let dir = assets("morph");
    let mut game = game(&dir);
    game.step().unwrap();
    let hero = named(game.world(), "Hero");
    let names = game
        .world()
        .get::<MorphNames>(hero)
        .expect("the spawn put the model's shape names on the entity")
        .clone();
    assert_eq!(
        names.index("jawOpen"),
        ackee_engine::asset::face::arkit_index("jawOpen"),
        "the figure's shapes are the fifty-two in their own order",
    );

    let held = through_host(game.world_mut(), |api, world| {
        api.set_face_weight(world, hero, "jawOpen", 0.75)
    });
    assert_eq!(held, Some(true));
    // The manual layer is written into the weights when the faces are advanced, not when it is
    // set, so the shape is read back after a step.
    game.step().unwrap();
    assert_eq!(
        through_host(game.world_mut(), |api, world| api
            .morph_weight(world, hero, "jawOpen")),
        Some(0.75),
        "the weight is found by name, through the names on the entity",
    );
    assert_eq!(
        through_host(game.world_mut(), |api, world| api.morph_weight(
            world,
            hero,
            "notATarget"
        )),
        Some(0.0),
        "a name the model has not got weighs nothing",
    );
}
