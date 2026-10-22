//! Phase 43e: additive loading in a networked session, over the loopback with latency and loss.
//!
//! The server adds and removes scenes; its client adds and removes the same ones, in the same
//! namespaces, without being sent a spawn for any of their entities (the server counts them as
//! level entities), and a replicated crate in an added scene moves on the client as the server
//! moves it. A client's own scene calls and streaming volumes defer to the server. Headless,
//! both sessions stepped by hand as `net_weather.rs` does.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetId, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::{AddedScenes, EngineRequests, Name, PrefabRequest, SceneId};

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
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    // Each machine's own streaming source, and a volume that streams the east level in around
    // x 40.
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
             collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
            (id: Some(2), name: Some("Source"), transform: (translation: (0.0, 1.0, 0.0)),
             streaming_source: Some(())),
            (id: Some(3), name: Some("East volume"), transform: (translation: (40.0, 0.0, 0.0)),
             streaming_volume: Some((half_extents: (5.0, 5.0, 5.0), levels: ["levels/east.ron"], margin: 5.0))),
        ])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("prefabs/barrel.ron"),
        r#"(name: Some("Barrel"), replicated: Some(()))"#,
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
    game_with(dir, None)
}

/// The game with a gameplay module loaded.
fn game_with(dir: &Path, module: Option<&Path>) -> Simulation {
    let mut app = App::new();
    if let Some(module) = module {
        app.load_module(module).unwrap();
    }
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
    // The server counts the added scene's entities as the level's: never a spawn to send.
    let server_session = |sim: &Simulation| {
        let session = sim.world().resource::<ServerSession>().unwrap();
        (
            session.is_level_entity(net_id.unwrap()),
            session.dynamic_entities(),
            session.stats.spawns,
        )
    };
    assert_eq!(server_session(&server), (true, Vec::new(), 0));
    let stats = |sim: &Simulation| sim.world().resource::<ClientSession>().unwrap().stats;
    assert_eq!(
        stats(&client).spawns,
        0,
        "no spawn messages for an added scene's entities"
    );
    assert!(stats(&client).scene_messages >= 1);
    // What the server spawns at run time is still sent, once: the count above can move.
    let world = server.world_mut();
    let barrel = world.spawn();
    world
        .resource_mut::<EngineRequests>()
        .unwrap()
        .prefabs
        .push(PrefabRequest {
            entity: barrel,
            path: "prefabs/barrel.ron".into(),
            transform: Transform::from_xyz(-3.0, 1.0, 0.0),
        });
    step(&mut [&mut server, &mut client], 30);
    assert_eq!(stats(&client).spawns, 1, "the barrel, and nothing else");
    assert_eq!(server_session(&server).2, 1);
    assert!(find(client.world(), "Barrel").is_some());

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
    assert_eq!(stats(&client).spawns, 1, "still only the barrel");
}

fn move_source(game: &mut Simulation, x: f32) {
    let world = game.world_mut();
    let source = find(world, "Source").unwrap();
    world.get_mut::<Transform>(source).unwrap().translation = Vec3::new(x, 1.0, 0.0);
}

/// A client's own `scene_add` and its own streaming volumes defer to the server: a scene the
/// client adds itself goes again, its source inside a volume streams nothing in, and the levels
/// come and stay as the server's volume, measuring the server's source, says.
#[test]
fn a_clients_own_scene_calls_and_volumes_defer_to_the_server() {
    let dir = assets("defer");
    let hub = LoopbackHub::with_seed(47);
    // Both run the probe module (its replicated fields are in the handshake), whose `Streamer`
    // makes the scene calls gameplay makes.
    let module = support::rust_module("probe_rust");
    let mut server = game_with(&dir, Some(&module));
    let mut client = game_with(&dir, Some(&module));
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client_with_conditions(CONDITIONS)).unwrap();
    step(&mut [&mut server, &mut client], 60);
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );

    // The client's source walks into the volume: on its own, that would stream east in.
    move_source(&mut client, 40.0);
    step(&mut [&mut server, &mut client], 90);
    assert_eq!(
        added(client.world()),
        [],
        "the client's volume does not act"
    );
    assert!(find(client.world(), "East crate").is_none());

    // Gameplay on the client asks for a scene and a scene change: neither is the client's to
    // make, so the calls answer no.
    let world = client.world_mut();
    let streamer = world.spawn_bundle((Transform::default(),));
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.add_script(world, streamer, "probe_rust.Streamer")
            .unwrap();
        host.call_function(world, streamer, "probe_rust.Streamer", "stream", &[])
            .unwrap();
    });
    let get = |client: &Simulation, name: &str| {
        let world = client.world();
        world
            .resource::<ScriptHost>()
            .unwrap()
            .get_property(world, streamer, "probe_rust.Streamer", name)
            .unwrap()
    };
    assert_eq!(get(&client, "east"), PropertyValue::I32(0), "no handle");
    assert_eq!(get(&client, "changed"), PropertyValue::Bool(false));
    // Engine code that adds a scene on the client anyway: it goes again at once, its entities
    // with it.
    ackee_engine::added_scenes::add_scene(client.world_mut(), "levels/west.ron").unwrap();
    step(&mut [&mut server, &mut client], 5);
    assert_eq!(added(client.world()), added(server.world()));
    assert_eq!(added(client.world()), []);
    assert!(find(client.world(), "West post").is_none());
    assert!(find(client.world(), "East crate").is_none());

    // The server's source walks in: the server streams east in, and the client follows.
    move_source(&mut server, 40.0);
    let mut frames = 0;
    while added(server.world()).is_empty() {
        step(&mut [&mut server, &mut client], 1);
        frames += 1;
        assert!(frames < 300, "the server's volume streamed nothing in");
    }
    step(&mut [&mut server, &mut client], 60);
    assert_eq!(
        added(client.world()),
        [(1, "levels/east.ron".to_owned(), true)]
    );
    assert_eq!(added(client.world()), added(server.world()));
    assert!(find(client.world(), "East crate").is_some());

    // The client's source walks away: east stays, while the server's source is in.
    move_source(&mut client, 0.0);
    step(&mut [&mut server, &mut client], 90);
    assert_eq!(added(client.world()), added(server.world()));
    assert_eq!(added(client.world()).len(), 1);
}
