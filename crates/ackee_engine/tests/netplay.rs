//! Networked play over the loopback: a server and clients running as separate worlds in
//! one process. Level entities line up by id, dynamic entities arrive through spawn
//! messages, snapshots keep clients at the server's state, and a lossy link still ends in
//! the same place.
//!
//! Interpolation is off here (`interpolate: false`), so a client holds the exact pose of
//! the snapshot it applied and replication can be checked value for value; the smoothing
//! interpolation adds is in `net_interpolation.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::App;
use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin, despawn_entity};
use ackee_engine::net::{LoopbackHub, NetEntityMap, NetId, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server, stop};
use ackee_engine::physics::RigidBody;
use ackee_engine::prelude::*;
use ackee_engine::scene::{EngineRequests, Name, PrefabRequest};

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Crate"), transform: (translation: (0.0, 4.0, 0.0), rotation: (0.2, 0.3, 0.1)), rigid_body: Some(()), collider: Some(()), replicated: Some((interpolate: false))),
    (id: Some(3), name: Some("Sign"), transform: (translation: (5.0, 1.0, 0.0)), replicated: Some((relevancy: Distance, distance: 10.0, interpolate: false))),
])"#;

const BOX_PREFAB: &str = r#"(name: Some("Box"), rigid_body: Some(()), collider: Some(()), replicated: Some((priority: 2.0, interpolate: false)))"#;

const BOX_ID: NetId = NetId(ackee_engine::net::ALLOCATED_IDS_START);

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_netplay_{}_{test}", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("prefabs/box.ron"), BOX_PREFAB).unwrap();
    dir
}

/// A game running the level, stepped by hand.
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

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn entity_by_id(world: &World, id: NetId) -> Option<Entity> {
    world.resource::<NetEntityMap>()?.entity(world, id)
}

fn transform_by_id(world: &World, id: NetId) -> Option<Transform> {
    world.get::<Transform>(entity_by_id(world, id)?).copied()
}

fn close(a: &Transform, b: &Transform) -> bool {
    (a.translation - b.translation).abs().max_element() <= 0.002
        && a.rotation.dot(b.rotation).abs() > 0.999
}

fn step_all(games: &mut [&mut Simulation]) {
    for game in games.iter_mut() {
        game.step().unwrap();
    }
}

#[test]
fn clients_follow_the_server_through_spawns_snapshots_and_despawns() {
    let dir = assets("follow");
    let hub = LoopbackHub::with_seed(5);
    let mut server = game(&dir);
    let mut good = game(&dir);
    let mut lossy = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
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
    assert_eq!(
        server.world().resource::<NetRole>(),
        Some(&NetRole::DedicatedServer)
    );
    assert_eq!(good.world().resource::<NetRole>(), Some(&NetRole::Client));

    // The server's crate transform by tick, to check clients against the snapshot they hold.
    let mut history: HashMap<u64, Transform> = HashMap::new();
    let mut box_history: HashMap<u64, Transform> = HashMap::new();
    let mut compared = 0;
    let mut late: Option<Simulation> = None;

    for frame in 0..240 {
        if frame == 30 {
            // The server spawns a box from a prefab: a dynamic entity.
            let world = server.world_mut();
            let entity = world.spawn();
            world
                .resource_mut::<EngineRequests>()
                .unwrap()
                .prefabs
                .push(PrefabRequest {
                    entity,
                    path: "prefabs/box.ron".into(),
                    transform: Transform {
                        translation: Vec3::new(3.0, 5.0, 0.0),
                        ..Transform::IDENTITY
                    },
                });
        }
        if frame == 100 {
            let mut joiner = game(&dir);
            start_client(joiner.world_mut(), hub.client()).unwrap();
            late = Some(joiner);
        }
        if frame == 180 {
            let world = server.world_mut();
            let entity = entity_by_id(world, BOX_ID).expect("the box exists on the server");
            despawn_entity(world, entity);
        }

        let mut games: Vec<&mut Simulation> = vec![&mut server, &mut good, &mut lossy];
        if let Some(joiner) = late.as_mut() {
            games.push(joiner);
        }
        step_all(&mut games);

        let world = server.world();
        let tick = world.resource::<ServerSession>().unwrap().session.tick();
        history.insert(tick, *world.get::<Transform>(find(world, "Crate")).unwrap());
        if let Some(transform) = transform_by_id(world, BOX_ID) {
            box_history.insert(tick, transform);
        }

        // The good client holds exactly the server's state of the snapshot tick it applied.
        let world = good.world();
        if let Some(server_tick) = world.resource::<ClientSession>().unwrap().server_tick {
            let mine = world.get::<Transform>(find(world, "Crate")).unwrap();
            let theirs = &history[&server_tick];
            assert!(close(mine, theirs), "frame {frame}: {mine:?} vs {theirs:?}");
            if let Some(theirs) = box_history.get(&server_tick)
                && let Some(mine) = transform_by_id(world, BOX_ID)
            {
                assert!(
                    close(&mine, theirs),
                    "frame {frame}: box {mine:?} vs {theirs:?}"
                );
            }
            compared += 1;
        }
    }
    assert!(compared > 150, "compared {compared} frames");

    // The dynamic box: spawned on every client with its prefab, then despawned.
    for (name, client) in [
        ("good", &good),
        ("lossy", &lossy),
        ("late", late.as_ref().unwrap()),
    ] {
        let world = client.world();
        let session = world.resource::<ClientSession>().unwrap();
        assert!(session.session.is_joined(), "{name} joined");
        assert!(session.stats.snapshots > 0, "{name} got snapshots");
        assert_eq!(
            session.stats.spawns,
            1,
            "{name} saw the box spawn: {:?}; server {:?}",
            session.stats,
            server.world().resource::<ServerSession>().unwrap().stats
        );
        assert_eq!(session.stats.despawns, 1, "{name} saw the box despawn");
        assert!(
            entity_by_id(world, BOX_ID).is_none(),
            "{name} removed the box"
        );
        assert!(session.dynamic_entities().is_empty());
        // Level entities line up by id without spawn messages.
        assert_eq!(entity_by_id(world, NetId(2)), Some(find(world, "Crate")));
    }
    let server_world = server.world();
    let server_session = server_world.resource::<ServerSession>().unwrap();
    assert_eq!(server_session.session.clients().len(), 3);
    assert!(server_session.stats.snapshots > 0);
    assert!(
        server_session.dynamic_entities().is_empty(),
        "the box is gone"
    );
    assert!(server_session.acked(ackee_engine::net::PeerId(1)).is_some());

    // The crate has settled; even the lossy client and the late joiner ended where the
    // server did.
    let final_crate = server_world
        .get::<Transform>(find(server_world, "Crate"))
        .unwrap();
    for (name, client) in [("lossy", &lossy), ("late", late.as_ref().unwrap())] {
        let world = client.world();
        let mine = world.get::<Transform>(find(world, "Crate")).unwrap();
        assert!(
            close(mine, final_crate),
            "{name}: {mine:?} vs {final_crate:?}"
        );
    }
    let sign = server_world
        .get::<Transform>(find(server_world, "Sign"))
        .unwrap();
    let mine = good
        .world()
        .get::<Transform>(find(good.world(), "Sign"))
        .unwrap();
    assert!(
        close(mine, sign),
        "the sign is 5 m from the origin; no client owns anything, so it is out of reach"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_spawned_box_carries_its_prefab_components_and_values() {
    let dir = assets("box");
    let hub = LoopbackHub::new();
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::ListenServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..5 {
        step_all(&mut [&mut server, &mut client]);
    }
    let world = server.world_mut();
    let entity = world.spawn();
    world
        .resource_mut::<EngineRequests>()
        .unwrap()
        .prefabs
        .push(PrefabRequest {
            entity,
            path: "prefabs/box.ron".into(),
            transform: Transform {
                translation: Vec3::new(-2.0, 0.5, 1.0),
                ..Transform::IDENTITY
            },
        });
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    let world = client.world();
    let entity = entity_by_id(world, BOX_ID).unwrap_or_else(|| {
        panic!(
            "the box arrived: server {:?} {:?} prefab-sourced {} replicated {} with ids {}, client {:?} {:?}",
            server.world().resource::<ServerSession>().unwrap().dynamic_entities(),
            server.world().resource::<ServerSession>().unwrap().stats,
            server.world().query_ref::<(Entity, &ackee_engine::scene::PrefabSource)>().count(),
            server.world().query_ref::<(Entity, &ackee_engine::net::Replicated)>().count(),
            server.world().query_ref::<(Entity, &NetId, &ackee_engine::net::Replicated)>().count(),
            world.resource::<ClientSession>().unwrap().stats,
            world.resource::<ClientSession>().unwrap().dynamic_entities(),
        )
    });
    assert!(
        world.has::<RigidBody>(entity),
        "the prefab's components came with it"
    );
    assert_eq!(world.get::<Name>(entity).map(|n| n.0.as_str()), Some("Box"));
    let transform = world.get::<Transform>(entity).unwrap();
    let theirs = transform_by_id(server.world(), BOX_ID).unwrap();
    assert!(close(transform, &theirs), "{transform:?} vs {theirs:?}");

    stop(client.world_mut());
    stop(server.world_mut());
    assert_eq!(
        client.world().resource::<NetRole>(),
        Some(&NetRole::Standalone)
    );
    assert!(client.world().resource::<ClientSession>().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A session client over a raw transport, joined to `server`, that sends what a test says.
fn raw_client(hub: &LoopbackHub, server: &Simulation) -> ackee_engine::net::NetClient {
    let schema = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .session
        .schema_hash();
    ackee_engine::net::NetClient::new(hub.client(), schema)
}

fn step_with_raw(games: &mut [&mut Simulation], raw: &mut [&mut ackee_engine::net::NetClient]) {
    for client in raw.iter_mut() {
        client.flush();
    }
    step_all(games);
    for client in raw.iter_mut() {
        client.update(Duration::from_secs_f64(1.0 / 60.0));
    }
}

#[test]
fn a_misbehaving_client_is_disconnected_and_the_rest_play_on() {
    use ackee_engine::net::{Channel, PeerId, wire};
    use ackee_engine::netplay::{Offense, STRIKE_LIMIT};

    let dir = assets("strikes");
    let hub = LoopbackHub::with_seed(9);
    let mut server = game(&dir);
    let mut good = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(good.world_mut(), hub.client()).unwrap();
    let mut clumsy = raw_client(&hub, &server);
    let mut hostile = raw_client(&hub, &server);
    let mut huge = raw_client(&hub, &server);
    for _ in 0..10 {
        step_with_raw(
            &mut [&mut server, &mut good],
            &mut [&mut clumsy, &mut hostile, &mut huge],
        );
    }
    for client in [&clumsy, &hostile, &huge] {
        assert!(client.is_joined(), "{:?}", client.state());
    }
    let session = |server: &Simulation| {
        let session = server.world().resource::<ServerSession>().unwrap();
        (session.stats, session.session.clients().len())
    };
    assert_eq!(session(&server).1, 4);

    // A few malformed messages cost points that drain away: the client stays.
    let clumsy_id = clumsy.client_id().unwrap();
    for _ in 0..3 {
        let send = clumsy
            .transport_mut()
            .send(PeerId::SERVER, Channel::Unreliable, &[wire::ACK]);
        send.unwrap();
    }
    step_with_raw(&mut [&mut server, &mut good], &mut [&mut clumsy]);
    step_with_raw(&mut [&mut server, &mut good], &mut [&mut clumsy]);
    let points = |server: &Simulation, peer| {
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .strikes(peer)
    };
    let held = points(&server, clumsy_id);
    assert!(
        held > 2.0 * Offense::Malformed.points() && held <= 3.0 * Offense::Malformed.points(),
        "{held}"
    );
    assert_eq!(session(&server).0.offenses, 3);
    for _ in 0..240 {
        step_with_raw(&mut [&mut server, &mut good], &mut [&mut clumsy]);
    }
    assert_eq!(points(&server, clumsy_id), 0.0, "the points drained");
    assert!(clumsy.is_joined());

    // Messages of kinds clients never send, and on channels they never use: disconnected.
    let unexpected = (STRIKE_LIMIT / Offense::Unexpected.points()) as usize + 1;
    for i in 0..unexpected {
        let channel = if i % 2 == 0 {
            Channel::Unreliable
        } else {
            Channel::ReliableUnordered
        };
        hostile
            .transport_mut()
            .send(PeerId::SERVER, channel, &[wire::SNAPSHOT, 1, 2, 3])
            .unwrap();
    }
    // Messages over their kind's limit: disconnected sooner.
    let rpc = vec![wire::RPC; wire::max_from_client(wire::RPC).unwrap() + 1];
    for _ in 0..3 {
        huge.transport_mut()
            .send(PeerId::SERVER, Channel::ReliableOrdered, &rpc)
            .unwrap();
    }
    for _ in 0..30 {
        step_with_raw(
            &mut [&mut server, &mut good],
            &mut [&mut clumsy, &mut hostile, &mut huge],
        );
    }
    let (stats, clients) = session(&server);
    assert_eq!(stats.kicked, 2, "{stats:?}");
    assert_eq!(clients, 2, "the good client and the clumsy one remain");
    assert!(!hostile.is_joined(), "{:?}", hostile.state());
    assert!(!huge.is_joined(), "{:?}", huge.state());
    assert!(clumsy.is_joined());
    let good_session = good.world().resource::<ClientSession>().unwrap();
    assert!(good_session.session.is_joined());
    assert_eq!(
        good_session.stats.offenses, 0,
        "the server sent nothing out of line"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// An agent in the level and one a prefab spawns at run time, each with a blackboard whose
/// flagged keys replicate and whose others do not.
const AGENT_LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Hound"), transform: (translation: (2.0, 0.0, 0.0)), replicated: Some((interpolate: false)),
     blackboard: Some((keys: [
        (name: "alert", type: Bool, replicated: true),
        (name: "target", type: Vector, replicated: true),
        (name: "mood", type: Name, replicated: true),
        (name: "pup", type: Entity, replicated: true),
        (name: "secret", type: Int),
     ]))),
])"#;

const PUP_PREFAB: &str = r#"(name: Some("Pup"), replicated: Some((interpolate: false)),
    blackboard: Some((keys: [
        (name: "alert", type: Bool, replicated: true),
        (name: "count", type: Int, replicated: true),
        (name: "secret", type: Int),
    ])))"#;

/// Phase 45b: blackboard keys flagged `replicated` reach a client over the loopback, for an
/// agent of the level and for one spawned at run time, and a client that joins later gets the
/// run-time agent with its values in the spawn; an entity key names the same agent on the
/// client; keys without the flag stay the server's.
#[test]
fn flagged_blackboard_keys_reach_the_client() {
    use ackee_engine::blackboard::{BlackboardValue, blackboard_get, blackboard_set};
    let dir = std::env::temp_dir().join(format!("ackee_netplay_{}_agents", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("level.ron"), AGENT_LEVEL).unwrap();
    std::fs::write(dir.join("prefabs/pup.ron"), PUP_PREFAB).unwrap();
    let hub = LoopbackHub::new();
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }

    // The level's agent.
    let world = server.world_mut();
    let hound = find(world, "Hound");
    assert!(blackboard_set(
        world,
        hound,
        "alert",
        BlackboardValue::Bool(true)
    ));
    assert!(blackboard_set(
        world,
        hound,
        "target",
        BlackboardValue::Vector([1.0, 2.0, 3.0])
    ));
    assert!(blackboard_set(
        world,
        hound,
        "mood",
        BlackboardValue::Name("hungry".into())
    ));
    assert!(blackboard_set(
        world,
        hound,
        "secret",
        BlackboardValue::Int(7)
    ));
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    let world = client.world();
    let hound = find(world, "Hound");
    assert_eq!(
        blackboard_get(world, hound, "alert"),
        Some(BlackboardValue::Bool(true))
    );
    assert_eq!(
        blackboard_get(world, hound, "target"),
        Some(BlackboardValue::Vector([1.0, 2.0, 3.0]))
    );
    assert_eq!(
        blackboard_get(world, hound, "mood"),
        Some(BlackboardValue::Name("hungry".into()))
    );
    assert_eq!(
        blackboard_get(world, hound, "secret"),
        Some(BlackboardValue::Int(0)),
        "not flagged, not sent"
    );

    // An agent spawned at run time, its keys written the frame it spawns and later.
    let world = server.world_mut();
    let pup = world.spawn();
    world
        .resource_mut::<EngineRequests>()
        .unwrap()
        .prefabs
        .push(PrefabRequest {
            entity: pup,
            path: "prefabs/pup.ron".into(),
            transform: Transform::IDENTITY,
        });
    step_all(&mut [&mut server]);
    let world = server.world_mut();
    assert!(blackboard_set(world, pup, "count", BlackboardValue::Int(3)));
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    let on_client = |client: &Simulation, key: &str| {
        let world = client.world();
        let pup = entity_by_id(world, BOX_ID).expect("the pup arrived");
        blackboard_get(world, pup, key)
    };
    assert_eq!(
        on_client(&client, "count"),
        Some(BlackboardValue::Int(3)),
        "written the frame after it spawned"
    );
    let world = server.world_mut();
    assert!(blackboard_set(world, pup, "count", BlackboardValue::Int(5)));
    assert!(blackboard_set(
        world,
        pup,
        "alert",
        BlackboardValue::Bool(true)
    ));
    assert!(blackboard_set(
        world,
        pup,
        "secret",
        BlackboardValue::Int(9)
    ));
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    assert_eq!(on_client(&client, "count"), Some(BlackboardValue::Int(5)));
    assert_eq!(
        on_client(&client, "alert"),
        Some(BlackboardValue::Bool(true))
    );
    assert_eq!(on_client(&client, "secret"), Some(BlackboardValue::Int(0)));

    // The level's agent names the run-time one: the client's key names its own copy.
    let world = server.world_mut();
    let hound = find(world, "Hound");
    assert!(blackboard_set(
        world,
        hound,
        "pup",
        BlackboardValue::Entity(pup.to_bits())
    ));
    // A client that joins now gets the pup with its values, and the hound's key.
    let mut late = game(&dir);
    start_client(late.world_mut(), hub.client()).unwrap();
    for _ in 0..15 {
        step_all(&mut [&mut server, &mut client, &mut late]);
    }
    for (name, joined) in [("first", &client), ("late", &late)] {
        let world = joined.world();
        let pup = entity_by_id(world, BOX_ID).expect("the pup");
        let hound = find(world, "Hound");
        assert_eq!(
            blackboard_get(world, hound, "pup"),
            Some(BlackboardValue::Entity(pup.to_bits())),
            "{name}"
        );
        assert_eq!(
            blackboard_get(world, pup, "count"),
            Some(BlackboardValue::Int(5)),
            "{name}"
        );
        assert_eq!(
            blackboard_get(world, hound, "secret"),
            Some(BlackboardValue::Int(0)),
            "{name}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const TREE_PREFAB: &str = r#"(name: Some("Tree"), replicated: Some((interpolate: false)),
    children: [(name: Some("Branch"), transform: (translation: (0.0, 1.0, 0.0)))])"#;

/// A prefab's children get ids on the server that its clients cannot know. A client that spawned
/// two such prefabs in one frame once gave their children the ids the server allocated next,
/// and so took the next spawn for one it already had; the children now have ids of the
/// client's own, and every later spawn arrives.
#[test]
fn a_prefabs_children_never_take_a_later_spawns_id() {
    let dir = std::env::temp_dir().join(format!("ackee_netplay_{}_trees", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("prefabs/tree.ron"), TREE_PREFAB).unwrap();
    let hub = LoopbackHub::new();
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..5 {
        step_all(&mut [&mut server, &mut client]);
    }
    let plant = |server: &mut Simulation, x: f32| {
        let world = server.world_mut();
        let entity = world.spawn();
        world
            .resource_mut::<EngineRequests>()
            .unwrap()
            .prefabs
            .push(PrefabRequest {
                entity,
                path: "prefabs/tree.ron".into(),
                transform: Transform::from_xyz(x, 0.0, 3.0),
            });
    };
    // Two in one frame, then a third.
    plant(&mut server, -4.0);
    plant(&mut server, 0.0);
    for _ in 0..5 {
        step_all(&mut [&mut server, &mut client]);
    }
    plant(&mut server, 4.0);
    for _ in 0..5 {
        step_all(&mut [&mut server, &mut client]);
    }
    let count = |world: &World, name: &str| {
        world
            .query_ref::<(Entity, &Name)>()
            .filter(|(_, n)| n.0 == name)
            .count()
    };
    assert_eq!(count(server.world(), "Tree"), 3);
    assert_eq!(count(client.world(), "Tree"), 3, "every spawn arrived");
    assert_eq!(count(client.world(), "Branch"), 3);
    let session = client.world().resource::<ClientSession>().unwrap();
    assert_eq!(session.stats.spawns, 3);
    // The branches' ids are the client's own.
    let world = client.world();
    for (entity, name) in world.query_ref::<(Entity, &Name)>() {
        if name.0 == "Branch" {
            let id = world.get::<NetId>(entity).unwrap();
            assert!(id.0 >= ackee_engine::net::LOCAL_IDS_START, "{id:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const EFFECTS_LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Target"), transform: (translation: (2.0, 0.0, 0.0)), replicated: Some((interpolate: false)),
     attributes: Some({"health": (base: 100.0, min: 0.0, max: 100.0), "speed": (base: 5.0)})),
])"#;

/// Phase 54b: an effect a client predicts on an entity the server simulates is settled by the
/// server's state, as movement is corrected: one the server never applies is gone with what it
/// did once the server's state for its tick is in, one the server applies too is the server's
/// (once, not twice), and a hit predicted after the server's latest tick stays shown until the
/// server answers it. Nothing in gameplay calls `settle_effect`.
#[test]
fn predicted_effects_are_settled_by_the_servers_state() {
    use ackee_engine::gameplay::{GameplayAttributes, apply_effect, attribute};
    let dir = std::env::temp_dir().join(format!("ackee_netplay_{}_effects", std::process::id()));
    std::fs::create_dir_all(dir.join("effects")).unwrap();
    std::fs::write(dir.join("level.ron"), EFFECTS_LEVEL).unwrap();
    std::fs::write(
        dir.join("effects/hit.effect.ron"),
        r#"(duration: Instant, modifiers: [(attribute: "health", value: -10.0)])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("effects/slow.effect.ron"),
        r#"(duration: Timed(30.0), modifiers: [(attribute: "speed", op: Multiply, value: 0.5)])"#,
    )
    .unwrap();
    let hub = LoopbackHub::new();
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    let pending = |client: &Simulation| {
        let target = find(client.world(), "Target");
        client
            .world()
            .get::<GameplayAttributes>(target)
            .unwrap()
            .effects
            .predictions()
            .len()
    };

    // Predicted and never applied by the server: rolled back.
    let target = find(client.world(), "Target");
    apply_effect(client.world_mut(), target, "effects/hit.effect.ron", true).unwrap();
    apply_effect(client.world_mut(), target, "effects/slow.effect.ron", true).unwrap();
    assert_eq!(attribute(client.world(), target, "health"), Some(90.0));
    assert_eq!(attribute(client.world(), target, "speed"), Some(2.5));
    assert_eq!(pending(&client), 2, "made at the client's tick");
    for _ in 0..20 {
        step_all(&mut [&mut server, &mut client]);
    }
    let target = find(client.world(), "Target");
    assert_eq!(pending(&client), 0, "answered by the server's state");
    assert_eq!(attribute(client.world(), target, "health"), Some(100.0));
    assert_eq!(attribute(client.world(), target, "speed"), Some(5.0));

    // Predicted, and applied by the server too: the server's, once.
    apply_effect(client.world_mut(), target, "effects/hit.effect.ron", true).unwrap();
    let on_server = find(server.world(), "Target");
    apply_effect(
        server.world_mut(),
        on_server,
        "effects/hit.effect.ron",
        false,
    )
    .unwrap();
    // Before the server's word, the prediction is shown over each snapshot that comes first.
    step_all(&mut [&mut server, &mut client]);
    assert_eq!(attribute(client.world(), target, "health"), Some(90.0));
    for _ in 0..20 {
        step_all(&mut [&mut server, &mut client]);
    }
    assert_eq!(pending(&client), 0);
    assert_eq!(
        attribute(client.world(), target, "health"),
        Some(90.0),
        "the server's 90, not 80"
    );
    assert_eq!(attribute(server.world(), on_server, "health"), Some(90.0));
}

const ABILITY_LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Target"), transform: (translation: (2.0, 0.0, 0.0)), replicated: Some((interpolate: false)),
     attributes: Some({"stamina": (base: 100.0, min: 0.0, max: 100.0)}),
     abilities: Some(["abilities/dash.ability.ron"])),
])"#;

/// Phase 87b: an ability a client predicts activating on an entity the server simulates is
/// settled by the server's state, as predicted effects are. One the server never activates is
/// rolled back: no activation, its cost and cooldown undone, its serial given back. One the
/// server activates too is kept, and the server's announcement of it does not play its cue a
/// second time. Nothing in gameplay settles anything.
#[test]
fn a_predicted_ability_the_server_rejects_is_rolled_back_over_the_loopback() {
    use ackee_engine::abilities::{ability_active, activate_ability, cues_of};
    use ackee_engine::gameplay::{GameplayAbilities, attribute, has_tag};
    let dir = std::env::temp_dir().join(format!("ackee_netplay_{}_abilities", std::process::id()));
    std::fs::create_dir_all(dir.join("effects")).unwrap();
    std::fs::create_dir_all(dir.join("abilities")).unwrap();
    std::fs::write(dir.join("level.ron"), ABILITY_LEVEL).unwrap();
    std::fs::write(
        dir.join("abilities/dash.ability.ron"),
        r#"(cost: Some("effects/cost.effect.ron"), cooldown: Some("effects/cooldown.effect.ron"),
            tasks: [Wait(0.25)], cues: [(cue: "Cue.Dash.Start")])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("effects/cost.effect.ron"),
        r#"(duration: Instant, modifiers: [(attribute: "stamina", value: -30.0)])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("effects/cooldown.effect.ron"),
        r#"(duration: Timed(30.0), tags: ["Cooldown.Dash"])"#,
    )
    .unwrap();
    const DASH: &str = "abilities/dash.ability.ron";
    let hub = LoopbackHub::new();
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    let predictions = |client: &Simulation| {
        let target = find(client.world(), "Target");
        client
            .world()
            .get::<GameplayAbilities>(target)
            .unwrap()
            .0
            .predictions()
            .len()
    };

    // Predicted, and never activated by the server: rolled back.
    let target = find(client.world(), "Target");
    assert_eq!(
        activate_ability(client.world_mut(), target, DASH, true),
        Ok(1)
    );
    assert_eq!(attribute(client.world(), target, "stamina"), Some(70.0));
    assert!(has_tag(client.world(), target, "Cooldown.Dash"));
    assert_eq!(predictions(&client), 1, "made at the client's tick");
    for _ in 0..20 {
        step_all(&mut [&mut server, &mut client]);
    }
    let target = find(client.world(), "Target");
    assert_eq!(predictions(&client), 0, "answered by the server's state");
    assert!(!ability_active(client.world(), target, DASH));
    assert_eq!(attribute(client.world(), target, "stamina"), Some(100.0));
    assert!(!has_tag(client.world(), target, "Cooldown.Dash"));
    let counts = client
        .world()
        .get::<GameplayAbilities>(target)
        .unwrap()
        .0
        .activation_counts();
    assert_eq!(counts, [(DASH.to_owned(), 0)], "its serial given back");

    // Predicted, and activated by the server too: kept, its cue played once.
    let cues_before = cues_of(client.world(), target).len();
    assert_eq!(
        activate_ability(client.world_mut(), target, DASH, true),
        Ok(2)
    );
    let on_server = find(server.world(), "Target");
    assert!(activate_ability(server.world_mut(), on_server, DASH, false).is_ok());
    for _ in 0..20 {
        step_all(&mut [&mut server, &mut client]);
    }
    assert_eq!(predictions(&client), 0);
    let counts = client
        .world()
        .get::<GameplayAbilities>(target)
        .unwrap()
        .0
        .activation_counts();
    assert_eq!(counts, [(DASH.to_owned(), 1)]);
    let starts = cues_of(client.world(), target)[cues_before..]
        .iter()
        .filter(|c| c.key.cue == "Cue.Dash.Start")
        .count();
    assert_eq!(starts, 1, "the predicted cue and the server's are one");
    assert_eq!(attribute(client.world(), target, "stamina"), Some(70.0));
    assert_eq!(attribute(server.world(), on_server, "stamina"), Some(70.0));
}
