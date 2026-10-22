//! Phase 46a: vehicles in real headless runs.
//!
//! The buggy sample driven by its recorded input twice replays to the same vehicle and physics
//! hashes; and over the loopback, a client predicting the car it drives keeps to the server's
//! within the arena's tolerance: few corrections, and the two agree where it comes to rest.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, Owner, PeerId, Replicated};
use ackee_engine::netplay::{ClientSession, start_client, start_server};
use ackee_engine::physics::Physics;
use ackee_engine::platform::{Input, InputRecording, KeyCode};
use ackee_engine::prelude::*;

/// The most corrections the arena's tests allow a client in a match.
const MAX_CORRECTIONS: u64 = 10;

#[test]
fn a_buggy_driven_by_a_recorded_input_replays_to_the_same_physics_hash() {
    let module = support::rust_module("buggy_rust");
    let assets = support::root().join("samples/terrain_assets");
    let drive = || {
        let dir = support::scratch("vehicles", "drive");
        let report = support::simulate_scene(
            Some(&module),
            &[],
            &assets.join("buggy.ron"),
            Some(&assets.join("buggy_input.ron")),
            InputRecording::load(&assets.join("replays/drive.ron")).unwrap(),
            600,
            &dir,
        );
        report.to_json()
    };
    let first = drive();
    let second = drive();
    assert_eq!(first, second, "the drive replays identically");
    assert!(
        first.contains("\"vehicles\""),
        "the buggy's hash is in the report:\n{first}"
    );
    let report: std::collections::BTreeMap<String, f64> = first
        .lines()
        .filter_map(|l| {
            let (k, v) = l.trim().trim_end_matches(',').split_once(": ")?;
            Some((k.trim_matches('"').to_owned(), v.parse().ok()?))
        })
        .collect();
    assert!(report["top_speed"] > 8.0, "it got going: {first}");
}

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (200.0, 0.5, 200.0))))),
    (id: Some(2), name: Some("Car"), transform: (translation: (0.0, 1.0, 0.0)),
     rigid_body: Some((mass: Some(700.0))),
     collider: Some((shape: Cuboid(half_extents: (0.9, 0.3, 1.6)))),
     vehicle: Some(()),
     replicated: Some((predict: Owner)),
     components: [(type: "Driver")]),
])"#;

const INPUT_MAP: &str = r#"(
    actions: { "Brake": [Key(Space)] },
    axes: {
        "Throttle": (negative: [Key(KeyS)], positive: [Key(KeyW)]),
        "Steer": (negative: [Key(KeyA)], positive: [Key(KeyD)]),
    },
    networked: (actions: ["Brake"], axes: ["Throttle", "Steer"]),
)"#;

fn assets(test: &str) -> PathBuf {
    let dir = support::scratch("vehicles", test);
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

fn step_all(server: &mut Simulation, client: &mut Simulation) {
    server.step().unwrap();
    client.step().unwrap();
}

fn car(world: &World) -> Vec3 {
    let car = support::named(world, "Car");
    world.get::<Transform>(car).unwrap().translation
}

fn press(client: &mut Simulation, key: KeyCode, down: bool) {
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(key, down);
}

#[test]
fn a_predicted_client_vehicle_reconciles_to_the_servers() {
    let dir = assets("predicted");
    let hub = LoopbackHub::with_seed(46);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    let on_server = support::named(server.world(), "Car");
    server
        .world_mut()
        .get_mut::<Replicated>(on_server)
        .unwrap()
        .owner = Owner::Client(PeerId(1));
    for _ in 0..30 {
        step_all(&mut server, &mut client);
    }
    client
        .world_mut()
        .resource_mut::<ClientSession>()
        .unwrap()
        .predict_world = true;
    for _ in 0..30 {
        step_all(&mut server, &mut client);
    }

    // Drive: throttle, a turn, then brake to a stop.
    press(&mut client, KeyCode::KeyW, true);
    for frame in 0..240 {
        if frame == 90 {
            press(&mut client, KeyCode::KeyD, true);
        }
        if frame == 150 {
            press(&mut client, KeyCode::KeyD, false);
        }
        step_all(&mut server, &mut client);
    }
    let moving_server = car(server.world());
    assert!(
        moving_server.length() > 10.0,
        "the server drove the client's car: {moving_server}"
    );
    press(&mut client, KeyCode::KeyW, false);
    press(&mut client, KeyCode::Space, true);
    for _ in 0..240 {
        step_all(&mut server, &mut client);
    }
    press(&mut client, KeyCode::Space, false);
    for _ in 0..60 {
        step_all(&mut server, &mut client);
    }

    let stats = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert!(stats.checks > 100, "{stats:?}");
    assert!(
        stats.corrections <= MAX_CORRECTIONS,
        "at most {MAX_CORRECTIONS} corrections: {stats:?}"
    );
    assert_eq!(stats.snapped, 0, "never too far behind to re-simulate");
    let (theirs, ours) = (car(server.world()), car(client.world()));
    assert!(
        theirs.distance(ours) < 0.2,
        "at rest, client {ours} and server {theirs} agree"
    );
    let speed = server
        .world()
        .resource::<Physics>()
        .unwrap()
        .vehicle_state(on_server)
        .unwrap()
        .speed;
    assert!(speed.abs() < 0.2, "and it stopped: {speed}");
}
