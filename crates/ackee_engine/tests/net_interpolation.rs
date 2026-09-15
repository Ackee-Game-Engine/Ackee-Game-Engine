//! Interpolation over the loopback: remote entities move smoothly on clients, a little
//! behind the server, over perfect and lossy links, and snap on teleports.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, NetworkConditions, Teleported};
use ackee_engine::netplay::{ClientSession, start_client, start_server};
use ackee_engine::platform::{Input, KeyCode};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Runner"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
])"#;

const INPUT_MAP: &str = r#"(
    actions: { "Jump": [Key(Space)] },
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)]) },
    networked: (actions: ["Jump"], axes: ["MoveRight"]),
)"#;

/// The most an interpolated entity may move between two frames (the teleport threshold).
const MAX_STEP: f32 = 0.5;

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_net_interp_{}_{test}", std::process::id()));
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

fn x_of(world: &World) -> f32 {
    world
        .get::<Transform>(find(world, "Runner"))
        .unwrap()
        .translation
        .x
}

fn step_all(games: &mut [&mut Simulation]) {
    for game in games.iter_mut() {
        game.step().unwrap();
    }
}

#[test]
fn remote_entities_move_smoothly_a_little_behind_the_server() {
    let dir = assets("smooth");
    let hub = LoopbackHub::with_seed(21);
    let mut server = game(&dir);
    let mut good = game(&dir);
    let mut lossy = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::ListenServer,
    )
    .unwrap();
    start_client(good.world_mut(), hub.client()).unwrap();
    start_client(
        lossy.world_mut(),
        hub.client_with_conditions(NetworkConditions {
            latency: Duration::from_millis(150),
            jitter: Duration::from_millis(20),
            loss: 0.05,
            ..NetworkConditions::PERFECT
        }),
    )
    .unwrap();
    // The listen server's own player drives the runner with the server's keyboard.
    for _ in 0..60 {
        step_all(&mut [&mut server, &mut good, &mut lossy]);
    }
    server
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::KeyD, true);

    let mut good_steps = Vec::new();
    let mut lossy_steps = Vec::new();
    let mut last = (x_of(good.world()), x_of(lossy.world()));
    for _ in 0..240 {
        step_all(&mut [&mut server, &mut good, &mut lossy]);
        let now = (x_of(good.world()), x_of(lossy.world()));
        good_steps.push(now.0 - last.0);
        lossy_steps.push(now.1 - last.1);
        last = now;
    }
    let server_x = x_of(server.world());
    assert!(server_x > 7.0, "the runner ran: {server_x}");
    for (name, steps, x, back, most_lag) in [
        ("good", &good_steps, last.0, 0.001, 0.5),
        // A lost snapshot leaves the lossy client extrapolating, and the pose that
        // follows can pull it back a little.
        ("lossy", &lossy_steps, last.1, 0.1, 1.0),
    ] {
        let biggest = steps.iter().cloned().fold(0.0f32, f32::max);
        assert!(
            biggest < MAX_STEP,
            "{name}: a jump of {biggest} m in one frame"
        );
        let smallest = steps.iter().cloned().fold(0.0f32, f32::min);
        assert!(smallest > -back, "{name}: went {smallest} m backwards");
        let lag = server_x - x;
        assert!(
            lag > 0.0 && lag < most_lag,
            "{name}: shown {lag} m behind the server"
        );
    }
    // With snapshots every other tick, interpolation moves the entity every frame.
    let moving = good_steps[60..].iter().filter(|s| **s > 0.001).count();
    assert!(
        moving >= 170,
        "the good client moved in {moving} of 180 frames"
    );
    let stats = good
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .interpolation_stats;
    assert!(stats.interpolated > 150, "{stats:?}");
    assert!(
        stats.interpolated > stats.extrapolated + stats.held,
        "{stats:?}"
    );
    let stats = lossy
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .interpolation_stats;
    assert!(stats.interpolated > 100, "{stats:?}");
    assert_eq!(stats.teleports, 0);

    // A teleport snaps: the server marks the move, clients jump once and go on smoothly.
    let runner = find(server.world(), "Runner");
    server
        .world_mut()
        .get_mut::<Transform>(runner)
        .unwrap()
        .translation
        .x += 20.0;
    let _ = server.world_mut().insert(runner, Teleported);
    let mut jumps = 0;
    let mut last = x_of(good.world());
    let mut biggest_after = 0.0f32;
    for frame in 0..60 {
        step_all(&mut [&mut server, &mut good, &mut lossy]);
        let now = x_of(good.world());
        let step = now - last;
        last = now;
        if step > 10.0 {
            jumps += 1;
        } else if frame > 20 {
            biggest_after = biggest_after.max(step);
        }
    }
    assert_eq!(jumps, 1, "one snap of about twenty metres");
    assert!(biggest_after < MAX_STEP, "smooth again: {biggest_after}");
    let stats = good
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .interpolation_stats;
    assert_eq!(stats.teleports, 1);
    assert!(
        server.world().get::<Teleported>(runner).is_none(),
        "the mark is cleared once a snapshot carried it"
    );

    // A jump longer than the teleport distance in one tick snaps too, unmarked.
    server
        .world_mut()
        .get_mut::<Transform>(runner)
        .unwrap()
        .translation
        .x -= 20.0;
    let mut jumps = 0;
    let mut last = x_of(good.world());
    for _ in 0..60 {
        step_all(&mut [&mut server, &mut good, &mut lossy]);
        let now = x_of(good.world());
        if (now - last).abs() > 10.0 {
            jumps += 1;
        }
        last = now;
    }
    assert_eq!(jumps, 1, "one snap back");
    let stats = good
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .interpolation_stats;
    assert_eq!(stats.teleports, 2, "{stats:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
