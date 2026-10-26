//! Phase 55c: networked play moves its origin. Over the loopback, a client walks its player
//! 30 km out while a second client watches: the server keeps its world near the player and
//! rebases as a standalone game does, its snapshots say where its origin is, and both clients
//! follow at the snapshot that says so. The walker's own prediction never disagrees with the
//! server, neither client sees anything jump at a rebase, and a beacon 6 km from where the
//! session started (24 km behind the walker at the end, far past the ±4 km the quantized wire
//! covers) is where it always was on both clients.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, Owner, PeerId, Replicated};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::platform::{Input, KeyCode};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::world_origin::WorldOrigin;

/// The player's speed, metres a second: a fast walk, so 30 km takes a test minutes, not
/// hours, and slower than the 4 m a tick the server takes for a teleport.
const SPEED: f32 = 200.0;

const LEVEL: &str = r#"(
    environment: (floating_origin: Some((threshold: 2048.0, step: 1024.0))),
    entities: [
        (id: Some(1), name: Some("Camera"), camera: Some(())),
        (id: Some(2), name: Some("Walker"), transform: (translation: (0.0, 1.0, 3.0)),
         replicated: Some((predict: Owner)),
         components: [(type: "Mover", properties: {"speed": 200.0})]),
        (id: Some(3), name: Some("Beacon"), transform: (translation: (6000.25, 2.0, -7.5)),
         replicated: Some(())),
    ],
)"#;

const INPUT_MAP: &str = r#"(
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)]) },
    networked: (axes: ["MoveRight"]),
)"#;

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee_net_large_worlds_{}_{test}",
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

/// Where an entity is, in absolute metres: its translation with the machine's origin added.
fn absolute(world: &World, name: &str) -> [f64; 3] {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    origin.absolute(
        world
            .get::<Transform>(find(world, name))
            .unwrap()
            .translation,
    )
}

fn origin(world: &World) -> WorldOrigin {
    world.resource::<WorldOrigin>().copied().unwrap_or_default()
}

#[test]
fn a_client_follows_a_player_walking_30_km_out_with_no_divergence_and_no_snap() {
    let dir = assets("walk");
    let hub = LoopbackHub::with_seed(5);
    let mut server = game(&dir);
    let mut walker = game(&dir);
    let mut watcher = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(walker.world_mut(), hub.client()).unwrap();
    start_client(watcher.world_mut(), hub.client()).unwrap();
    let mine = find(server.world(), "Walker");
    server
        .world_mut()
        .get_mut::<Replicated>(mine)
        .unwrap()
        .owner = Owner::Client(PeerId(1));
    let step = |server: &mut Simulation, walker: &mut Simulation, watcher: &mut Simulation| {
        server.step().unwrap();
        walker.step().unwrap();
        watcher.step().unwrap();
    };
    for _ in 0..30 {
        step(&mut server, &mut walker, &mut watcher);
    }
    assert!(
        walker
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
            && watcher
                .world()
                .resource::<ClientSession>()
                .unwrap()
                .session
                .is_joined()
    );
    walker
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::KeyD, true);

    let per_frame = f64::from(SPEED) / 60.0;
    let mut last_walker = absolute(walker.world(), "Walker");
    let mut last_watched = absolute(watcher.world(), "Walker");
    let mut walker_steps = Vec::new();
    let mut watched_steps = Vec::new();
    let mut beacon_error = 0.0f64;
    let mut frames = 0;
    while absolute(server.world(), "Walker")[0] < 30_000.0 {
        step(&mut server, &mut walker, &mut watcher);
        frames += 1;
        assert!(frames < 12_000, "the walk takes too long");
        let now = absolute(walker.world(), "Walker");
        walker_steps.push(now[0] - last_walker[0]);
        // Not a centimetre off its line, at any rebase.
        assert!(
            (now[1] - 1.0).abs() < 1e-3 && (now[2] - 3.0).abs() < 1e-3,
            "frame {frames}: {now:?}"
        );
        last_walker = now;
        let seen = absolute(watcher.world(), "Walker");
        watched_steps.push(seen[0] - last_watched[0]);
        last_watched = seen;
        for world in [walker.world(), watcher.world()] {
            let beacon = absolute(world, "Beacon");
            beacon_error = beacon_error
                .max((beacon[0] - 6000.25).abs())
                .max((beacon[1] - 2.0).abs())
                .max((beacon[2] + 7.5).abs());
        }
    }
    // A few more frames for the snapshots in flight.
    for _ in 0..30 {
        step(&mut server, &mut walker, &mut watcher);
    }

    // The server moved its origin as the walker went, and both clients followed it there.
    let server_origin = origin(server.world());
    assert!(server_origin.epoch >= 12, "{server_origin:?}");
    assert!(server_origin.offset[0] > 27_000.0, "{server_origin:?}");
    for client in [walker.world(), watcher.world()] {
        let followed = origin(client);
        assert_eq!(followed.offset, server_origin.offset);
        assert_eq!(followed.epoch, server_origin.epoch);
        let session = client.resource::<ClientSession>().unwrap();
        assert_eq!(
            session.stats.rebases, server_origin.epoch,
            "every rebase followed"
        );
        assert_eq!(session.world_origin().offset, server_origin.offset);
    }
    let rebased = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .stats
        .rebases;
    assert_eq!(rebased, server_origin.epoch);

    // No divergence: the walker's prediction agreed with the server at every check, across
    // every rebase, and nothing was re-simulated.
    let prediction = walker
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert!(prediction.checks > 1000, "{prediction:?}");
    assert_eq!(prediction.corrections, 0, "{prediction:?}");
    assert_eq!(prediction.snapped, 0, "{prediction:?}");

    // No snap: once walking, the walker moves a whole number of ticks at its pace every
    // frame (its clock runs a tick more or less now and then to stay ahead of the server),
    // the frames it rebased on too; the watcher sees it move smoothly (interpolated, a little
    // behind), never back and never a jump.
    let walking = &walker_steps[5..];
    let worst = walking
        .iter()
        .map(|s| {
            let ticks = (s / per_frame).round();
            assert!((0.0..=2.0).contains(&ticks), "a step of {s} m");
            (s - ticks * per_frame).abs()
        })
        .fold(0.0, f64::max);
    assert!(
        worst < 0.01,
        "the walker's step was off its pace by {worst} m"
    );
    let watched = &watched_steps[30..];
    assert!(
        watched.iter().all(|s| *s > -1e-3 && *s < per_frame * 2.0),
        "the watcher saw a jump: {:?}",
        watched
            .iter()
            .enumerate()
            .filter(|(_, s)| **s <= -1e-3 || **s >= per_frame * 2.0)
            .take(5)
            .collect::<Vec<_>>()
    );
    let watcher_stats = watcher
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .interpolation_stats;
    assert_eq!(watcher_stats.teleports, 0, "{watcher_stats:?}");

    // The end: all three agree where the walker is (the watcher a little behind), 30 km out.
    let at_server = absolute(server.world(), "Walker");
    let at_walker = absolute(walker.world(), "Walker");
    let at_watcher = absolute(watcher.world(), "Walker");
    assert!(at_server[0] > 30_000.0);
    assert!(
        (at_walker[0] - at_server[0]).abs() < per_frame * 8.0,
        "{at_walker:?} {at_server:?}"
    );
    assert!(
        (at_watcher[0] - at_server[0]).abs() < per_frame * 12.0,
        "{at_watcher:?} {at_server:?}"
    );

    // The beacon, 24 km behind the walker at the end and so far past the ±4 km the quantized
    // wire covers, was where it is all along, to the millimetre.
    assert!(beacon_error < 1e-3, "the beacon was {beacon_error} m off");
    let local = watcher
        .world()
        .get::<Transform>(find(watcher.world(), "Beacon"))
        .unwrap()
        .translation;
    assert!(local.x < -20_000.0, "{local}");
    let _ = std::fs::remove_dir_all(&dir);
}
