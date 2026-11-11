//! Phase 79d: point graphs generated at run time for the cells round the streaming sources,
//! within a budget, the same on a server and its client.
//!
//! The server walks a replicated streaming source along a runtime volume; its client sees the
//! source move a tenth of a second later over a lossy loopback, so it makes each cell on a
//! later frame than the server does, and makes the same bytes. Headless, both sessions stepped
//! by hand as `net_scenes.rs` does.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::procedural::{ProceduralCellRequests, ProceduralCells};
use ackee_engine::scene::Name;

const CONDITIONS: NetworkConditions = NetworkConditions {
    latency: Duration::from_millis(100),
    jitter: Duration::ZERO,
    loss: 0.05,
    duplicate: 0.0,
    reorder: 0.0,
};

const MEADOW: &str = r#"(seed: 31, cell: 16.0, nodes: [
    (id: "grid", op: Grid(spacing: 2.0, jitter: 0.8)),
    (id: "patches", op: Noise(attribute: "n", scale: 20.0, octaves: 3), inputs: ["grid"]),
    (id: "dense", op: Density(attribute: Some("n")), inputs: ["patches"]),
    (id: "thin", op: Thin, inputs: ["dense"]),
    (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.6, 1.4), tilt: 8.0), inputs: ["thin"]),
    (id: "flowers", op: Spawn(place: [Prefab("prefabs/flower.ron"), Prefab("prefabs/daisy.ron")]), inputs: ["turn"]),
    (id: "stones", op: Surface(radius: 5.0)),
    (id: "rocks", op: Spawn(place: [Prefab("prefabs/stone.ron")]), inputs: ["stones"]),
])"#;

fn assets(test: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/net-procedural")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("pcg")).unwrap();
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("pcg/meadow.pcg.ron"), MEADOW).unwrap();
    for name in ["flower", "daisy", "stone"] {
        std::fs::write(
            dir.join(format!("prefabs/{name}.ron")),
            "(mesh: Some(Sphere))",
        )
        .unwrap();
    }
    // A walker the server moves (a streaming source on both machines, its place replicated),
    // and a long runtime volume it walks along.
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
             collider: Some((shape: Cuboid(half_extents: (300.0, 0.5, 60.0))))),
            (id: Some(2), name: Some("Walker"), transform: (translation: (-100.0, 1.0, 0.0)),
             streaming_source: Some(()), replicated: Some(())),
            (id: Some(3), name: Some("Meadow"), transform: (translation: (0.0, 0.0, 0.0)),
             procedural: Some((graph: "pcg/meadow.pcg.ron", half_extents: (120.0, 10.0, 24.0),
                 runtime: true, budget: 2, radius: 24.0,
                 edits: [Removed(1), Moved(key: 2, translation: (0.0, 0.0, 0.0), rotation: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))]))),
        ])"#,
    )
    .unwrap();
    dir
}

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
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn step(games: &mut [&mut Simulation], frames: usize) {
    for _ in 0..frames {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
    }
}

fn find(world: &World, name: &str) -> Option<Entity> {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
}

/// The cells a machine has made, with their hashes.
fn cells(world: &World) -> Vec<((i32, i32), u64)> {
    let meadow = find(world, "Meadow").unwrap();
    world
        .get::<ProceduralCells>(meadow)
        .map(|c| c.cells.iter().map(|(k, v)| (*k, v.hash)).collect())
        .unwrap_or_default()
}

/// How many generated instances a machine holds (named with their point's key).
fn generated(world: &World) -> usize {
    world
        .query_ref::<&Name>()
        .filter(|n| ackee_engine::pcg::edits::key_of_name(&n.0).is_some())
        .count()
}

#[test]
fn a_generated_cell_is_identical_on_server_and_client() {
    let dir = assets("identical");
    let hub = LoopbackHub::with_seed(79);
    let (mut server, mut client) = (game(&dir), game(&dir));
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client_with_conditions(CONDITIONS)).unwrap();
    while !client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .session
        .is_joined()
    {
        step(&mut [&mut server, &mut client], 1);
    }
    // The server walks its source 200 m along the volume, a metre a frame, and never makes
    // more than the budget's two cells in a frame.
    let walker = find(server.world(), "Walker").unwrap();
    let mut most_in_a_frame = 0;
    let mut slowest_ms = 0.0f32;
    let mut seen_on_client = std::collections::BTreeMap::new();
    let mut seen_on_server = std::collections::BTreeMap::new();
    for _ in 0..200 {
        let before = cells(server.world()).len();
        server
            .world_mut()
            .get_mut::<Transform>(walker)
            .unwrap()
            .translation
            .x += 1.0;
        step(&mut [&mut server, &mut client], 1);
        let now = cells(server.world());
        most_in_a_frame = most_in_a_frame.max(now.len().saturating_sub(before));
        seen_on_server.extend(now);
        seen_on_client.extend(cells(client.world()));
        let meadow = find(server.world(), "Meadow").unwrap();
        if let Some(made) = server.world().get::<ProceduralCells>(meadow) {
            for cell in made.cells.values() {
                slowest_ms = slowest_ms.max(cell.ms);
            }
        }
    }
    // The client's source arrives late; let it catch up.
    step(&mut [&mut server, &mut client], 60);
    seen_on_server.extend(cells(server.world()));
    seen_on_client.extend(cells(client.world()));
    assert!(most_in_a_frame <= 2, "{most_in_a_frame} cells in one frame");
    let (on_server, on_client) = (cells(server.world()), cells(client.world()));
    assert!(on_server.len() >= 8, "{on_server:?}");
    assert_eq!(on_server, on_client, "the cells held now, and their bytes");
    // Every cell either made, the same bytes on both, whenever each made it.
    for (cell, hash) in &seen_on_server {
        if let Some(other) = seen_on_client.get(cell) {
            assert_eq!(hash, other, "cell {cell:?}");
        }
    }
    assert!(
        seen_on_server.len() > on_server.len(),
        "cells behind the walker were dropped"
    );
    // The instances are each machine's own, not replicated: as many on each as the cells
    // spawned.
    let meadow = find(server.world(), "Meadow").unwrap();
    let spawned: usize = server
        .world()
        .get::<ProceduralCells>(meadow)
        .unwrap()
        .cells
        .values()
        .map(|c| c.entities.len())
        .sum();
    assert!(spawned > 100, "{spawned}");
    assert_eq!(generated(server.world()), spawned);
    assert_eq!(generated(client.world()), spawned);
    eprintln!(
        "{} cells held ({} made over the walk), {spawned} instances, slowest cell {slowest_ms:.2} ms ({:.0} fps)",
        on_server.len(),
        seen_on_server.len(),
        1000.0 / slowest_ms.max(1e-3)
    );
}

/// Another system can say which cells a volume holds (Phase 77's streaming cells, when they
/// come): the volume makes those, within its budget, and drops the rest.
#[test]
fn requested_cells_replace_the_streaming_sources() {
    let dir = assets("requested");
    let mut game = game(&dir);
    step(&mut [&mut game], 1);
    let meadow = find(game.world(), "Meadow").unwrap();
    let wanted = vec![(3, 0), (3, -1), (4, 0), (-6, 0), (-6, -1)];
    let _ = game
        .world_mut()
        .insert(meadow, ProceduralCellRequests(wanted.clone()));
    step(&mut [&mut game], 1);
    assert_eq!(cells(game.world()).len(), 2, "two a frame");
    step(&mut [&mut game], 3);
    let held: Vec<(i32, i32)> = cells(game.world()).into_iter().map(|(c, _)| c).collect();
    let mut expected = wanted.clone();
    expected.sort();
    assert_eq!(held, expected);
    // The same cells from a fresh game, made in another order, are the same bytes.
    let mut again = self::game(&dir);
    step(&mut [&mut again], 1);
    let meadow_again = find(again.world(), "Meadow").unwrap();
    let mut reversed = wanted;
    reversed.reverse();
    let _ = again
        .world_mut()
        .insert(meadow_again, ProceduralCellRequests(reversed));
    step(&mut [&mut again], 4);
    assert_eq!(cells(again.world()), cells(game.world()));
}

#[test]
fn the_script_bridge_asks_a_runtime_volume_and_removes_an_instance_for_good() {
    use ackee_engine::procedural::EngineProcedural;
    use ackee_script_host::ProceduralApi;
    let bridge = EngineProcedural;
    let dir = assets("bridge");
    let mut game = game(&dir);
    step(&mut [&mut game], 1);
    let meadow = find(game.world(), "Meadow").unwrap();
    let walker = find(game.world(), "Walker").unwrap();
    // Not a volume: nothing, refused.
    assert_eq!(bridge.cells(game.world(), walker), None);
    assert!(!bridge.request_cells(game.world_mut(), walker, Some(vec![(0, 0)])));
    assert_eq!(
        bridge.instances_near(game.world(), walker, [0.0; 3], 10.0),
        None
    );
    assert_eq!(bridge.remove(game.world_mut(), walker, 5), None);
    assert_eq!(bridge.point_key(game.world(), walker), None);

    // Two cells asked for; two a frame.
    assert!(bridge.request_cells(game.world_mut(), meadow, Some(vec![(0, 0), (1, 0)])));
    step(&mut [&mut game], 1);
    let held = bridge.cells(game.world(), meadow).unwrap();
    assert_eq!(held, cells(game.world()));
    assert_eq!(
        held.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
        [(0, 0), (1, 0)]
    );

    // The instances near a point, nearest first, each with its point's key.
    let center = [8.0, 0.0, 8.0];
    let near = bridge
        .instances_near(game.world(), meadow, center, 6.0)
        .unwrap();
    assert!(near.len() > 2, "{}", near.len());
    let distance = |e: Entity| {
        game.world()
            .get::<Transform>(e)
            .unwrap()
            .translation
            .distance(Vec3::from_array(center))
    };
    assert!(near.windows(2).all(|w| distance(w[0]) <= distance(w[1])));
    assert!(near.iter().all(|&e| distance(e) <= 6.0));
    let everything = bridge
        .instances_near(game.world(), meadow, center, 1000.0)
        .unwrap();
    assert_eq!(everything.len(), generated(game.world()));
    let victim = near[0];
    let key = bridge
        .point_key(game.world(), victim)
        .expect("a generated instance's key");

    // Removed: taken out of its cell for the caller to despawn, and an edit kept.
    assert_eq!(
        bridge.remove(game.world_mut(), meadow, key),
        Some(Some(victim))
    );
    assert_eq!(
        bridge.remove(game.world_mut(), meadow, key),
        Some(None),
        "once"
    );
    game.world_mut().despawn(victim);
    let count = generated(game.world());
    // The cell dropped and made again leaves it out; every other instance comes back.
    assert!(bridge.request_cells(game.world_mut(), meadow, Some(vec![(1, 0)])));
    step(&mut [&mut game], 1);
    assert!(bridge.request_cells(game.world_mut(), meadow, Some(vec![(0, 0), (1, 0)])));
    step(&mut [&mut game], 1);
    assert_eq!(generated(game.world()), count);
    let keys: Vec<u64> = bridge
        .instances_near(game.world(), meadow, center, 1000.0)
        .unwrap()
        .into_iter()
        .filter_map(|e| bridge.point_key(game.world(), e))
        .collect();
    assert!(!keys.contains(&key));

    // Handed back to the streaming sources.
    assert!(bridge.request_cells(game.world_mut(), meadow, None));
    assert!(game.world().get::<ProceduralCellRequests>(meadow).is_none());
}
