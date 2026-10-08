//! The net_arena sample (`samples/net_arena_*`) played over the loopback: a dedicated server
//! and two clients load the sample's scene and gameplay module. Players spawn for the
//! clients that join and move with their input, a client's shots at a moving player are
//! judged where that client saw it, a kill ragdolls the body on every machine and scores,
//! the respawn snaps back, pickups announce themselves through RepNotify, crates follow the
//! server, and a client that leaves takes its player with it. A C++ server takes Rust clients.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{
    LoopbackHub, LoopbackRelayHub, NetRole, NetworkConditions, Owner, PeerId, RelayClient,
    RelayServer, Replicated, Transport,
};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server, stop};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::prelude::*;
use ackee_engine::ragdoll::{Ragdoll, RagdollMode};
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;
use ackee_project::Project;

const PLAYER: &str = "net_arena.Player";
const PICKUP: &str = "net_arena.Pickup";

fn samples() -> PathBuf {
    support::root().join("samples")
}

/// The sample's scene with a module, as the player would run it.
fn game(module: &Path, save: &str) -> Simulation {
    let project = Project::load(&samples().join("net_arena_rust")).unwrap();
    let layers = &project.manifest.physics.layers;
    let assets = samples().join("net_arena_assets");
    let mut app = App::new();
    app.load_module(module).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: assets.clone(),
            scene: assets.join("level.ron"),
            save_dir: support::scratch("net_arena", save),
        },
        input_map: Some(assets.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: CollisionLayers::new(&layers.names, &layers.ignore).unwrap(),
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

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// Every player in a world, with its owner.
fn players(world: &World) -> Vec<(Entity, Owner)> {
    let mut players: Vec<(Entity, Owner)> = world
        .query_ref::<(Entity, &Name, &Replicated)>()
        .filter(|(_, name, _)| name.0 == "Player")
        .map(|(entity, _, replicated)| (entity, replicated.owner))
        .collect();
    players.sort_by_key(|(entity, _)| entity.to_bits());
    players
}

fn player_of(world: &World, client: u64) -> Entity {
    players(world)
        .into_iter()
        .find(|(_, owner)| *owner == Owner::Client(PeerId(client)))
        .map(|(entity, _)| entity)
        .unwrap_or_else(|| panic!("no player of client {client}"))
}

fn position(world: &World, entity: Entity) -> Vec3 {
    world.get::<Transform>(entity).unwrap().translation
}

fn property(world: &World, entity: Entity, type_name: &str, field: &str) -> PropertyValue {
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, type_name, field)
        .unwrap_or_else(|| panic!("no {type_name}.{field}"))
}

fn int(world: &World, entity: Entity, field: &str) -> i32 {
    match property(world, entity, PLAYER, field) {
        PropertyValue::I32(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn flag(world: &World, entity: Entity, type_name: &str, field: &str) -> bool {
    match property(world, entity, type_name, field) {
        PropertyValue::Bool(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

/// The ragdoll mode of a player's body.
fn body_mode(world: &World, player: Entity) -> RagdollMode {
    let body = world
        .query_ref::<(Entity, &Name, &Parent)>()
        .find(|(_, name, parent)| name.0 == "Body" && parent.0 == player)
        .map(|(e, _, _)| e)
        .expect("a body");
    world
        .get::<Ragdoll>(body)
        .expect("a ragdoll")
        .mode()
        .clone()
}

fn key(game: &mut Simulation, key: KeyCode, down: bool) {
    game.world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(key, down);
}

/// Has `shooter`'s own player (on that client) fire at `target` as that client sees it.
fn fire_at(game: &mut Simulation, shooter: Entity, target: Vec3) {
    let world = game.world_mut();
    let eye = position(world, shooter) + Vec3::Y * 0.6;
    let args = [
        PropertyValue::Vec3(eye.to_array()),
        PropertyValue::Vec3((target - eye).to_array()),
    ];
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(world, shooter, "Player", "fire", &args)
        })
        .unwrap();
}

/// How the machines of a test are linked: the loopback transport, or the relay transport over
/// a stand-in relay service (Phase 44c). Every test here runs over both, unchanged.
enum Links {
    Loopback(LoopbackHub),
    Relay {
        hub: LoopbackRelayHub,
        server: Option<u64>,
    },
}

impl Links {
    fn loopback(seed: u64) -> Self {
        Links::Loopback(LoopbackHub::with_seed(seed))
    }

    fn relay(seed: u64) -> Self {
        Links::Relay {
            hub: LoopbackRelayHub::with_seed(seed),
            server: None,
        }
    }

    fn server(&mut self) -> Option<Box<dyn Transport>> {
        match self {
            Links::Loopback(hub) => Some(Box::new(hub.server()?)),
            Links::Relay { hub, server } => {
                let transport = RelayServer::new(hub.endpoint());
                *server = Some(transport.relay_id());
                Some(Box::new(transport))
            }
        }
    }

    fn client(&self) -> Box<dyn Transport> {
        self.client_with_conditions(NetworkConditions::PERFECT)
    }

    fn client_with_conditions(&self, conditions: NetworkConditions) -> Box<dyn Transport> {
        match self {
            Links::Loopback(hub) => Box::new(hub.client_with_conditions(conditions)),
            Links::Relay { hub, server } => Box::new(RelayClient::new(
                hub.endpoint_with_conditions(conditions),
                server.expect("the server first"),
            )),
        }
    }
}

#[test]
fn the_arena_plays_over_the_network() {
    the_arena_plays(Links::loopback(17));
}

/// Phase 44c: the same, over the relay transport.
#[test]
fn the_arena_plays_over_the_relay() {
    the_arena_plays(Links::relay(17));
}

fn the_arena_plays(mut hub: Links) {
    let module = support::rust_module("net_arena_rust");
    let mut server = game(&module, "server");
    let mut a = game(&module, "a");
    let mut b = game(&module, "b");
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(a.world_mut(), hub.client()).unwrap();
    // B plays over a slower link, so what it sees lags behind the server.
    start_client(
        b.world_mut(),
        hub.client_with_conditions(NetworkConditions {
            latency: Duration::from_millis(60),
            ..NetworkConditions::PERFECT
        }),
    )
    .unwrap();
    step(&mut [&mut server, &mut a, &mut b], 120);

    // A player each, owned by its client, on every machine; none for the dedicated server.
    for world in [server.world(), a.world(), b.world()] {
        let owners: Vec<Owner> = players(world).into_iter().map(|(_, o)| o).collect();
        assert_eq!(owners.len(), 2, "{owners:?}");
        assert!(owners.contains(&Owner::Client(PeerId(1))));
        assert!(owners.contains(&Owner::Client(PeerId(2))));
    }
    let a_on_server = player_of(server.world(), 1);
    let b_on_server = player_of(server.world(), 2);
    let a_on_a = player_of(a.world(), 1);
    let a_on_b = player_of(b.world(), 1);
    let b_on_b = player_of(b.world(), 2);
    let home = position(server.world(), a_on_server);
    assert!((home - Vec3::new(0.0, 0.9, 11.0)).length() < 0.2, "{home}");

    // A strafes left with its own input: the server moves it, A predicts it, B follows.
    key(&mut a, KeyCode::KeyA, true);
    step(&mut [&mut server, &mut a, &mut b], 30);
    let mut compensated = 0;
    for shot in 0..4 {
        step(&mut [&mut server, &mut a, &mut b], 12);
        // B shoots at where it sees A, which is well behind where the server has A now.
        let seen = position(b.world(), a_on_b);
        let actual = position(server.world(), a_on_server);
        if (seen - actual).length() > 0.5 {
            compensated += 1;
        }
        fire_at(&mut b, b_on_b, seen + Vec3::Y * 0.3);
        assert!(shot < 3 || compensated > 0);
    }
    step(&mut [&mut server, &mut a, &mut b], 12);
    key(&mut a, KeyCode::KeyA, false);
    step(&mut [&mut server, &mut a, &mut b], 10);
    assert!(compensated >= 3, "the shots were aimed at the past");
    let session = server.world().resource::<ServerSession>().unwrap();
    assert!(session.lag_stats.rewinds >= 4, "{:?}", session.lag_stats);

    // Four hits killed A: B scored, and every machine ragdolled A's body.
    assert_eq!(int(server.world(), b_on_server, "hits"), 4);
    assert_eq!(int(server.world(), a_on_server, "health"), 0);
    assert!(flag(server.world(), a_on_server, PLAYER, "dead"));
    assert_eq!(int(server.world(), b_on_server, "score"), 1);
    assert_eq!(
        int(a.world(), player_of(a.world(), 2), "score"),
        1,
        "the score replicates"
    );
    for (world, player) in [
        (server.world(), a_on_server),
        (a.world(), a_on_a),
        (b.world(), a_on_b),
    ] {
        assert_eq!(body_mode(world, player), RagdollMode::Dynamic);
        assert!(flag(world, player, PLAYER, "dead"));
    }

    // Three seconds later A respawns at home: the clients snap it there and stand it up.
    let teleports = b
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .interpolation_stats
        .teleports;
    step(&mut [&mut server, &mut a, &mut b], 200);
    assert!(!flag(server.world(), a_on_server, PLAYER, "dead"));
    assert_eq!(int(server.world(), a_on_server, "health"), 100);
    assert!((position(server.world(), a_on_server) - home).length() < 0.2);
    for (world, player) in [(a.world(), a_on_a), (b.world(), a_on_b)] {
        assert!(!flag(world, player, PLAYER, "dead"));
        assert_eq!(body_mode(world, player), RagdollMode::Kinematic);
        assert!((position(world, player) - home).length() < 0.2);
    }
    assert!(
        b.world()
            .resource::<ClientSession>()
            .unwrap()
            .interpolation_stats
            .teleports
            > teleports,
        "the respawn snapped"
    );

    // A pickup taken on the server disappears on the clients through its RepNotify, and
    // comes back eight seconds later.
    let pickup = find(server.world(), "Pickup1");
    let taken = server
        .world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(world, pickup, "Pickup", "take", &[])
        });
    assert_eq!(taken.unwrap(), Some(PropertyValue::Bool(true)));
    step(&mut [&mut server, &mut a, &mut b], 20);
    for world in [a.world(), b.world()] {
        let pickup = find(world, "Pickup1");
        assert!(!flag(world, pickup, PICKUP, "available"));
        assert_eq!(
            property(world, pickup, PICKUP, "changes"),
            PropertyValue::I32(1)
        );
    }
    step(&mut [&mut server, &mut a, &mut b], 480);
    for world in [a.world(), b.world()] {
        let pickup = find(world, "Pickup1");
        assert!(flag(world, pickup, PICKUP, "available"));
        assert_eq!(
            property(world, pickup, PICKUP, "changes"),
            PropertyValue::I32(2)
        );
    }

    // A shot knocks the top crate off the stack; both clients follow it.
    let top = position(server.world(), find(server.world(), "Crate6"));
    fire_at(&mut b, b_on_b, top);
    step(&mut [&mut server, &mut a, &mut b], 180);
    let landed = position(server.world(), find(server.world(), "Crate6"));
    assert!(
        (landed - top).length() > 0.5,
        "the crate moved: {top} -> {landed}"
    );
    for world in [a.world(), b.world()] {
        let seen = position(world, find(world, "Crate6"));
        assert!((seen - landed).length() < 0.05, "{seen} vs {landed}");
    }
    assert!(
        a.world()
            .resource::<ClientSession>()
            .unwrap()
            .interpolation_stats
            .interpolated
            > 0
    );

    // B leaves: its player goes with it, everywhere.
    stop(b.world_mut());
    step(&mut [&mut server, &mut a], 90);
    for world in [server.world(), a.world()] {
        let owners: Vec<Owner> = players(world).into_iter().map(|(_, o)| o).collect();
        assert_eq!(owners, [Owner::Client(PeerId(1))]);
    }
}

#[test]
fn a_cpp_server_takes_rust_clients() {
    cpp_server_takes_rust_clients(Links::loopback(5));
}

/// Phase 44c: the same, over the relay transport.
#[test]
fn a_cpp_server_takes_rust_clients_over_the_relay() {
    cpp_server_takes_rust_clients(Links::relay(5));
}

fn cpp_server_takes_rust_clients(mut hub: Links) {
    let Some(cpp) = support::cpp_module("net_arena_cpp") else {
        return;
    };
    let rust = support::rust_module("net_arena_rust");
    let mut server = game(&cpp, "cpp_server");
    let mut client = game(&rust, "rust_client");
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::ListenServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    step(&mut [&mut server, &mut client], 60);
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined(),
        "the schemas agree across languages"
    );
    // The host's player and the client's, on both.
    for world in [server.world(), client.world()] {
        let owners: Vec<Owner> = players(world).into_iter().map(|(_, o)| o).collect();
        assert!(owners.contains(&Owner::Server), "{owners:?}");
        assert!(owners.contains(&Owner::Client(PeerId(1))), "{owners:?}");
    }
    let mine = player_of(server.world(), 1);
    let before = position(server.world(), mine);
    key(&mut client, KeyCode::KeyW, true);
    step(&mut [&mut server, &mut client], 60);
    let after = position(server.world(), mine);
    assert!(
        (after - before).length() > 3.0,
        "the Rust client's input moves its player on the C++ server: {before} -> {after}"
    );
}
