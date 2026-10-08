//! Phase 43e: additive loading in a networked session, over the loopback with latency and loss.
//!
//! The server adds and removes scenes; its client adds and removes the same ones, in the same
//! namespaces, without being sent a spawn for any of their entities, and a replicated crate in
//! an added scene moves on the client as the server moves it. Headless, both sessions stepped by hand as `net_weather.rs` does.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetId, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::scene::{AddedScenes, Name, SceneId};

const CONDITIONS: NetworkConditions = NetworkConditions {
    latency: Duration::from_millis(100),
    jitter: Duration::ZERO,
    loss: 0.05,
    duplicate: 0.0,
    reorder: 0.0,
};

fn assets(test: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/net-scenes")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("levels")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
             collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
        ])"#,
    )
    .unwrap();
    // Both files have an entity 1: their namespaces keep them apart on both machines.
    std::fs::write(
        dir.join("levels/east.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("East crate"), transform: (translation: (5.0, 4.0, 0.0)),
             rigid_body: Some((mass: Some(8.0))),
             collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)))),
             replicated: Some(())),
            (id: Some(2), name: Some("East post"), transform: (translation: (6.0, 1.0, 0.0))),
        ])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("levels/west.ron"),
        r#"(entities: [(id: Some(1), name: Some("West post"), transform: (translation: (-6.0, 1.0, 0.0)))])"#,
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

/// The added scenes, as (namespace, path, loaded).
fn added(world: &World) -> Vec<(u64, String, bool)> {
    world
        .resource::<AddedScenes>()
        .map(|a| {
            a.scenes
                .iter()
                .map(|s| (s.namespace, s.path.clone(), s.loaded))
                .collect()
        })
        .unwrap_or_default()
}

fn ids(world: &World, name: &str) -> Option<(SceneId, Option<NetId>)> {
    let entity = find(world, name)?;
    Some((
        *world.get::<SceneId>(entity)?,
        world.get::<NetId>(entity).copied(),
    ))
}

#[test]
fn a_client_adds_and_removes_the_scenes_its_server_does() {
    let dir = assets("follow");
    let hub = LoopbackHub::with_seed(43);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    // A scene the server added before the client joined.
    ackee_engine::added_scenes::add_scene(server.world_mut(), "levels/east.ron").unwrap();
    step(&mut [&mut server], 30);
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
    step(&mut [&mut server, &mut client], 30);
    assert_eq!(added(client.world()), added(server.world()));
    assert_eq!(
        added(client.world()),
        [(1, "levels/east.ron".to_owned(), true)]
    );
    // The same entities, with the same ids, and none of them sent as a spawn.
    for name in ["East crate", "East post"] {
        let on_server = ids(server.world(), name).unwrap();
        assert_eq!(ids(client.world(), name), Some(on_server), "{name}");
    }
    let (crate_id, net_id) = ids(client.world(), "East crate").unwrap();
    assert_eq!(
        crate_id,
        SceneId(ackee_engine::scene::ids::namespaced(1, 1))
    );
    assert!(net_id.is_some_and(|id| !id.is_allocated()), "{net_id:?}");
    let stats = |sim: &Simulation| sim.world().resource::<ClientSession>().unwrap().stats;
    assert_eq!(
        stats(&client).spawns,
        0,
        "no spawn messages for an added scene's entities"
    );
    assert!(stats(&client).scene_messages >= 1);

    // The crate falls on the server, and the client sees it where the server has it.
    step(&mut [&mut server, &mut client], 120);
    let height = |sim: &Simulation| {
        let world = sim.world();
        world
            .get::<Transform>(find(world, "East crate").unwrap())
            .unwrap()
            .translation
            .y
    };
    assert!(height(&server) < 1.0, "the crate fell: {}", height(&server));
    assert!((height(&client) - height(&server)).abs() < 0.1);

    // The server swaps east for west: the client follows, in the namespace the server used.
    let east = server.world().resource::<AddedScenes>().unwrap().scenes[0].handle;
    ackee_engine::added_scenes::remove_scene(server.world_mut(), east);
    ackee_engine::added_scenes::add_scene(server.world_mut(), "levels/west.ron").unwrap();
    step(&mut [&mut server, &mut client], 60);
    assert_eq!(added(client.world()), added(server.world()));
    assert_eq!(added(server.world()).len(), 1);
    assert!(find(client.world(), "East crate").is_none());
    assert!(find(client.world(), "East post").is_none());
    assert_eq!(
        ids(client.world(), "West post"),
        ids(server.world(), "West post")
    );
    let sent = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .stats
        .scene_messages;
    assert!(sent >= 2, "{sent}");
}
