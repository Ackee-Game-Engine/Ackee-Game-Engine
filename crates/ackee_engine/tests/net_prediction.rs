//! Client prediction over the loopback: the client simulates the entity it owns ahead of
//! the server, agrees with it while nothing surprises it, and re-simulates from the
//! server's state when something does, with the jump smoothed away on screen.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, Owner, PeerId, Replicated};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::physics::Physics;
use ackee_engine::platform::{Input, KeyCode};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (50.0, 0.5, 50.0))))),
    (id: Some(2), name: Some("Mine"), replicated: Some((predict: Owner)), components: [(type: "Mover", properties: {})]),
    (id: Some(3), name: Some("Ball"), transform: (translation: (5.0, 1.0, 0.0)), rigid_body: Some(()), collider: Some((shape: Ball(radius: 0.5))), replicated: Some((predict: Owner))),
])"#;

const INPUT_MAP: &str = r#"(
    actions: { "Jump": [Key(Space)] },
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)]) },
    networked: (actions: ["Jump"], axes: ["MoveRight"]),
)"#;

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee_net_prediction_{}_{test}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("input.ron"), INPUT_MAP).unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.load_module(support::rust_module("probe_rust")).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: Some(dir.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn x_of(world: &World, name: &str) -> f32 {
    world
        .get::<Transform>(find(world, name))
        .unwrap()
        .translation
        .x
}

fn step_all(games: &mut [&mut Simulation]) {
    for game in games.iter_mut() {
        game.step().unwrap();
    }
}

/// A server and a joined client that owns "Mine" and "Ball".
fn session(dir: &Path) -> (Simulation, Simulation) {
    let hub = LoopbackHub::with_seed(11);
    let mut server = game(dir);
    let mut client = game(dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for name in ["Mine", "Ball"] {
        let entity = find(server.world(), name);
        server
            .world_mut()
            .get_mut::<Replicated>(entity)
            .unwrap()
            .owner = Owner::Client(PeerId(1));
    }
    for _ in 0..20 {
        step_all(&mut [&mut server, &mut client]);
    }
    let world = client.world();
    assert!(
        world
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );
    assert_eq!(
        world.get::<Replicated>(find(world, "Mine")).unwrap().owner,
        Owner::Client(PeerId(1)),
        "ownership reached the client"
    );
    (server, client)
}

#[test]
fn the_client_predicts_its_entity_and_reconciles_a_surprise() {
    let dir = assets("mover");
    let (mut server, mut client) = session(&dir);
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::KeyD, true);
    for _ in 0..90 {
        step_all(&mut [&mut server, &mut client]);
    }
    // Prediction: the client is ahead of the server and every check agreed.
    let mine_client = x_of(client.world(), "Mine");
    let mine_server = x_of(server.world(), "Mine");
    assert!(
        mine_client > mine_server + 0.02,
        "client {mine_client} ahead of server {mine_server}"
    );
    let stats = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert!(stats.checks > 10, "{stats:?}");
    assert_eq!(stats.corrections, 0, "{stats:?}");

    // The server disagrees: it moves the entity a metre (a hit, a teleport).
    let entity = find(server.world(), "Mine");
    server
        .world_mut()
        .get_mut::<Transform>(entity)
        .unwrap()
        .translation
        .x += 1.0;
    let mut corrected_at = None;
    let mut offset_seen = 0.0f32;
    for frame in 0..90 {
        step_all(&mut [&mut server, &mut client]);
        let world = client.world();
        let stats = world.resource::<ClientSession>().unwrap().prediction_stats;
        if stats.corrections > 0 && corrected_at.is_none() {
            corrected_at = Some(frame);
            assert!(
                (1..=16).contains(&stats.resimulated_ticks),
                "re-simulated {} ticks",
                stats.resimulated_ticks
            );
            // Shown where it was, simulated where the server says: the difference is the
            // smoothing offset, on the way to zero.
            let mine = find(world, "Mine");
            let shown = world
                .get::<GlobalTransform>(mine)
                .expect("a smoothed render transform")
                .0
                .translation
                .x;
            offset_seen = (shown - x_of(world, "Mine")).abs();
        }
    }
    let corrected_at = corrected_at.expect("the mismatch was noticed");
    assert!(
        corrected_at < 10,
        "noticed within a few frames, at {corrected_at}"
    );
    assert!(
        offset_seen > 0.5,
        "the jump was hidden: offset {offset_seen}"
    );
    let stats = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert_eq!(
        stats.corrections, 1,
        "one correction, then agreement again: {stats:?}"
    );
    assert_eq!(stats.snapped, 0);
    // A second later the client is again ahead of the server by its lead, and the offset
    // has faded.
    let world = client.world();
    let lead = (x_of(world, "Mine") - x_of(server.world(), "Mine")).abs();
    assert!(lead < 0.5, "client and server agree up to the lead: {lead}");
    let mine = find(world, "Mine");
    let faded = world
        .get::<GlobalTransform>(mine)
        .is_none_or(|g| (g.0.translation.x - x_of(world, "Mine")).abs() < 0.002);
    assert!(faded, "the offset decays away");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_predicted_body_is_simulated_locally_and_corrected_with_the_physics_world() {
    let dir = assets("ball");
    let (mut server, mut client) = session(&dir);
    client
        .world_mut()
        .resource_mut::<ClientSession>()
        .unwrap()
        .predict_world = true;
    // The client simulates its own ball (dynamic), unlike the server's other bodies.
    let ball = find(client.world(), "Ball");
    assert_eq!(
        client
            .world()
            .get::<ackee_engine::physics::RigidBody>(ball)
            .unwrap()
            .0
            .kind,
        ackee_engine::scene::format::BodyKind::Dynamic,
        "a predicted body stays dynamic on the client"
    );
    for _ in 0..60 {
        step_all(&mut [&mut server, &mut client]);
    }
    let stats = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert!(stats.checks > 5, "{stats:?}");
    assert_eq!(stats.corrections, 0, "a resting ball agrees: {stats:?}");

    // The server kicks the ball.
    let entity = find(server.world(), "Ball");
    server
        .world_mut()
        .resource_mut::<Physics>()
        .unwrap()
        .set_linear_velocity(entity, Vec3::new(3.0, 2.0, 0.0));
    for _ in 0..240 {
        step_all(&mut [&mut server, &mut client]);
    }
    let stats = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert!(stats.corrections >= 1, "the kick was a surprise: {stats:?}");
    let theirs = server.world().get::<Transform>(entity).unwrap().translation;
    let mine = client.world().get::<Transform>(ball).unwrap().translation;
    assert!(
        (mine - theirs).length() < 0.25,
        "settled together: {mine} vs {theirs}"
    );
    assert!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .stats
            .snapshots
            > 0
    );
    let _ = std::fs::remove_dir_all(&dir);
}
