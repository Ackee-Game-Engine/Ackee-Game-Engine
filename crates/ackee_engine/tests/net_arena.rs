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
use ackee_engine::netplay::{
    ClientSession, HostMigration, ServerSession, start_client, start_client_migrating,
    start_client_rejoining, start_server, stop,
};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::prelude::*;
use ackee_engine::ragdoll::{Ragdoll, RagdollMode};
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;
use ackee_engine::voice_chat::VoiceChat;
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

/// Phase 61a: a client cut off for ten seconds, by the condition simulator, rejoins its seat
/// with its score and its character. The server keeps them while it is away; the client tries
/// again every second, and back in, takes the same character under its new id, sees the world
/// again and plays on.
#[test]
fn a_client_cut_for_ten_seconds_rejoins_with_its_score_and_character() {
    let module = support::rust_module("net_arena_rust");
    let hub = LoopbackHub::with_seed(23);
    // Quiet links time out, as UDP's do.
    hub.set_timeout(Some(Duration::from_secs(3)));
    let mut server = game(&module, "rejoin_server");
    let mut a = game(&module, "rejoin_a");
    let mut b = game(&module, "rejoin_b");
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(a.world_mut(), hub.client()).unwrap();
    let again = hub.clone();
    start_client_rejoining(
        b.world_mut(),
        hub.client(),
        Box::new(move || Ok(Box::new(again.client()) as Box<dyn Transport>)),
    )
    .unwrap();
    step(&mut [&mut server, &mut a, &mut b], 120);

    // B scores: four shots at A, who stands still.
    let b_on_b = player_of(b.world(), 2);
    let a_on_b = player_of(b.world(), 1);
    for _ in 0..4 {
        step(&mut [&mut server, &mut a, &mut b], 12);
        let at = position(b.world(), a_on_b) + Vec3::Y * 0.3;
        fire_at(&mut b, b_on_b, at);
    }
    step(&mut [&mut server, &mut a, &mut b], 30);
    let b_on_server = player_of(server.world(), 2);
    assert_eq!(int(server.world(), b_on_server, "score"), 1);

    // The cut: nothing passes either way for ten seconds, new connections included.
    let cut = NetworkConditions {
        loss: 1.0,
        ..NetworkConditions::PERFECT
    };
    hub.set_conditions(PeerId(2), cut);
    hub.set_default_conditions(cut);
    step(&mut [&mut server, &mut a, &mut b], 600);
    let session = server.world().resource::<ServerSession>().unwrap();
    assert_eq!(
        session.session.away_clients(),
        vec![PeerId(2)],
        "its seat is kept"
    );
    assert_eq!(players(server.world()).len(), 2, "and its character");
    assert_eq!(int(server.world(), b_on_server, "score"), 1);
    let reconnect = b
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .reconnect
        .as_ref()
        .unwrap();
    assert!(reconnect.trying(), "{reconnect:?}");

    // The line comes back: B's next attempt takes its seat back.
    hub.set_default_conditions(NetworkConditions::PERFECT);
    step(&mut [&mut server, &mut a, &mut b], 180);
    let session = b.world().resource::<ClientSession>().unwrap();
    assert_eq!(session.reconnect.as_ref().unwrap().rejoins, 1);
    let new = session.session.client_id().expect("joined again");
    assert_ne!(new, PeerId(2), "a new connection, under a new id");
    assert!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .away_clients()
            .is_empty()
    );
    // The same character on the server, now the new connection's, with its score; and every
    // machine sees it so.
    assert_eq!(player_of(server.world(), new.0), b_on_server);
    assert_eq!(int(server.world(), b_on_server, "score"), 1);
    let b_again = player_of(b.world(), new.0);
    assert_eq!(int(b.world(), b_again, "score"), 1);
    assert_eq!(int(a.world(), player_of(a.world(), new.0), "score"), 1);
    assert_eq!(players(b.world()).len(), 2, "B sees the world again, once");

    // Its input works again: it strafes, the server moves it and B predicts it.
    let from = position(server.world(), b_on_server);
    key(&mut b, KeyCode::KeyA, true);
    step(&mut [&mut server, &mut a, &mut b], 60);
    key(&mut b, KeyCode::KeyA, false);
    let moved = position(server.world(), b_on_server) - from;
    assert!(moved.length() > 1.0, "{moved}");
    let seen = position(b.world(), b_again) - position(server.world(), b_on_server);
    assert!(seen.length() < 0.5, "{seen}");
}

/// A second of a loud tone, as a microphone at 48 kHz would hear it frame by frame.
fn speak(game: &mut Simulation, frame: usize) {
    let start = frame * 800;
    let samples: Vec<f32> = (start..start + 800)
        .map(|i| 0.3 * (i as f32 * 300.0 * std::f32::consts::TAU / 48_000.0).sin())
        .collect();
    game.world_mut()
        .resource_mut::<VoiceChat>()
        .unwrap()
        .feed(&samples);
}

fn voice(game: &Simulation) -> &VoiceChat {
    game.world().resource::<VoiceChat>().unwrap()
}

/// Phase 61c: what one client's microphone hears reaches the other through the server, as
/// Opus, and is played; not back to the speaker. Muting the speaker stops the server sending
/// it; proximity voice holds back a speaker out of range.
#[test]
fn a_clients_voice_reaches_the_other_and_stops_when_muted() {
    let module = support::rust_module("net_arena_rust");
    let hub = LoopbackHub::with_seed(29);
    let mut server = game(&module, "voice_server");
    let mut a = game(&module, "voice_a");
    let mut b = game(&module, "voice_b");
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(a.world_mut(), hub.client()).unwrap();
    start_client(b.world_mut(), hub.client()).unwrap();
    step(&mut [&mut server, &mut a, &mut b], 60);

    for frame in 0..60 {
        speak(&mut a, frame);
        step(&mut [&mut server, &mut a, &mut b], 1);
    }
    step(&mut [&mut server, &mut a, &mut b], 10);
    let (sent, heard) = (voice(&a).stats.sent, voice(&b).stats.received);
    assert!(sent >= 45, "a second is fifty frames: {sent}");
    assert!(heard + 2 >= sent, "B heard A: {heard} of {sent}");
    assert_eq!(voice(&b).speakers(), vec![1], "only A spoke");
    let (played, lost, _) = voice(&b).decoder_stats(1).unwrap();
    assert!(played >= 40 && lost <= 2, "played {played}, lost {lost}");
    assert!(voice(&b).talking(1));
    assert_eq!(
        voice(&b).mix_of(1),
        Some((1.0, 0.0)),
        "no range: full, centred"
    );
    assert!(voice(&a).speakers().is_empty(), "nobody hears themselves");
    assert_eq!(voice(&server).stats.routed, sent);

    // B mutes A: the server stops sending A to B.
    b.world_mut()
        .resource_mut::<VoiceChat>()
        .unwrap()
        .mute_player(1, true);
    step(&mut [&mut server, &mut a, &mut b], 10);
    for frame in 60..90 {
        speak(&mut a, frame);
        step(&mut [&mut server, &mut a, &mut b], 1);
    }
    step(&mut [&mut server, &mut a, &mut b], 10);
    assert_eq!(voice(&b).stats.received, heard, "muted");
    assert_eq!(voice(&server).stats.routed, sent, "held back at the server");

    // Unmuted, but out of range: proximity voice holds A back too.
    b.world_mut()
        .resource_mut::<VoiceChat>()
        .unwrap()
        .mute_player(1, false);
    server
        .world_mut()
        .resource_mut::<VoiceChat>()
        .unwrap()
        .range = Some(0.25);
    step(&mut [&mut server, &mut a, &mut b], 10);
    for frame in 90..120 {
        speak(&mut a, frame);
        step(&mut [&mut server, &mut a, &mut b], 1);
    }
    step(&mut [&mut server, &mut a, &mut b], 10);
    assert_eq!(voice(&b).stats.received, heard, "out of range");
    server
        .world_mut()
        .resource_mut::<VoiceChat>()
        .unwrap()
        .range = None;
    for frame in 120..150 {
        speak(&mut a, frame);
        step(&mut [&mut server, &mut a, &mut b], 1);
    }
    step(&mut [&mut server, &mut a, &mut b], 10);
    assert!(voice(&b).stats.received > heard + 20, "heard again");
}

/// A lobby's record of who hosts, as a platform's lobby would keep it.
type Lobby = std::sync::Arc<std::sync::Mutex<Option<u64>>>;

fn migration(hub: &LoopbackRelayHub, lobby: &Lobby) -> HostMigration {
    let (host_hub, host_lobby) = (hub.clone(), lobby.clone());
    let (join_hub, join_lobby) = (hub.clone(), lobby.clone());
    HostMigration::new(
        Box::new(move || {
            let server = RelayServer::new(host_hub.endpoint());
            *host_lobby.lock().unwrap() = Some(server.relay_id());
            Ok(Box::new(server) as Box<dyn Transport>)
        }),
        Box::new(move |_successor| {
            let host = join_lobby.lock().unwrap().ok_or("no host yet")?;
            Ok(Box::new(RelayClient::new(join_hub.endpoint(), host)) as Box<dyn Transport>)
        }),
    )
}

fn host_player(world: &World) -> Entity {
    players(world)
        .into_iter()
        .find(|(_, owner)| *owner == Owner::Server)
        .unwrap()
        .0
}

/// Phase 61b: in the net arena over the relay, the listen server's host quits mid-round. The
/// client with the lowest id takes over from the world it holds, the other reconnects to it
/// and takes its character back, the host's character goes as a departed player's does, and
/// the round goes on with the score kept.
#[test]
fn the_host_quits_mid_round_and_the_round_goes_on() {
    let module = support::rust_module("net_arena_rust");
    let hub = LoopbackRelayHub::with_seed(31);
    let lobby: Lobby = Default::default();
    let mut host = game(&module, "migrate_host");
    let mut a = game(&module, "migrate_a");
    let mut b = game(&module, "migrate_b");
    let server = RelayServer::new(hub.endpoint());
    let first_host = server.relay_id();
    *lobby.lock().unwrap() = Some(first_host);
    start_server(host.world_mut(), server, NetRole::ListenServer).unwrap();
    for game in [&mut a, &mut b] {
        let again = hub.clone();
        start_client_migrating(
            game.world_mut(),
            RelayClient::new(hub.endpoint(), first_host),
            Box::new(move || {
                Ok(Box::new(RelayClient::new(again.endpoint(), first_host)) as Box<dyn Transport>)
            }),
            migration(&hub, &lobby),
        )
        .unwrap();
    }
    step(&mut [&mut host, &mut a, &mut b], 120);
    let id = |game: &Simulation| {
        game.world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .client_id()
            .unwrap()
            .0
    };
    let (a_id, b_id) = (id(&a), id(&b));
    assert!(a_id < b_id, "A succeeds");
    assert_eq!(players(host.world()).len(), 3);

    // B scores off A.
    let b_on_b = player_of(b.world(), b_id);
    let a_on_b = player_of(b.world(), a_id);
    for _ in 0..4 {
        step(&mut [&mut host, &mut a, &mut b], 12);
        let at = position(b.world(), a_on_b) + Vec3::Y * 0.3;
        fire_at(&mut b, b_on_b, at);
    }
    step(&mut [&mut host, &mut a, &mut b], 30);
    assert_eq!(int(host.world(), player_of(host.world(), b_id), "score"), 1);

    // The host quits.
    stop(host.world_mut());
    drop(host);
    step(&mut [&mut a, &mut b], 180);

    assert_eq!(
        a.world().resource::<NetRole>(),
        Some(&NetRole::ListenServer)
    );
    let session = a.world().resource::<ServerSession>().unwrap();
    assert_eq!(session.migration.as_ref().unwrap().migrations, 1);
    assert!(session.session.away_clients().is_empty(), "B took its seat");
    let b_new = id(&b);
    let session = b.world().resource::<ClientSession>().unwrap();
    assert_eq!(session.reconnect.as_ref().unwrap().rejoins, 1);
    assert_eq!(session.migration.as_ref().unwrap().successor, Some(a_id));
    // Two players are left: A's, now the host's, and B's, with its score.
    let owners: Vec<Owner> = players(a.world()).into_iter().map(|(_, o)| o).collect();
    assert_eq!(owners.len(), 2, "{owners:?}");
    assert!(owners.contains(&Owner::Server));
    let b_on_a = player_of(a.world(), b_new);
    assert_eq!(int(a.world(), b_on_a, "score"), 1);
    assert_eq!(players(b.world()).len(), 2);
    assert_eq!(int(b.world(), player_of(b.world(), b_new), "score"), 1);

    // The round goes on: the new host walks, and B strafes on it.
    let a_player = host_player(a.world());
    let (from_a, from_b) = (position(a.world(), a_player), position(a.world(), b_on_a));
    key(&mut a, KeyCode::KeyW, true);
    key(&mut b, KeyCode::KeyA, true);
    step(&mut [&mut a, &mut b], 60);
    assert!((position(a.world(), a_player) - from_a).length() > 1.0);
    assert!((position(a.world(), b_on_a) - from_b).length() > 1.0);
}

/// Phase 40 in the replay the parity row runs: the camera starts the ambience bed, the shots
/// are positional container voices, and they duck the bed, a report line for each turn of the
/// ducking with its frame.
#[test]
fn the_gunfire_ducks_the_ambience_bed() {
    let project = Project::load(&samples().join("net_arena_rust")).unwrap();
    let layers = &project.manifest.physics.layers;
    let assets = samples().join("net_arena_assets");
    let recording = ackee_engine::platform::InputRecording::load(&assets.join("replays/play.ron"))
        .expect("the parity row's replay");
    let report = support::simulate_scene_with_graphics(
        Some(&support::rust_module("net_arena_rust")),
        &[],
        &assets.join("level.ron"),
        Some(&assets.join("input.ron")),
        CollisionLayers::new(&layers.names, &layers.ignore).unwrap(),
        &Default::default(),
        &project.manifest.audio,
        recording,
        600,
        &support::scratch("net_arena", "ducking"),
    );
    let lines = &report.sounds;
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("container ") && l.contains("/arena_hum.sound.ron ambience ")),
        "the bed: {lines:?}"
    );
    let shots = lines
        .iter()
        .filter(|l| l.starts_with("container ") && l.contains("/shot.sound.ron sfx "))
        .count();
    let ducks: Vec<&String> = lines.iter().filter(|l| l.starts_with("duck ")).collect();
    eprintln!("{shots} shots, ducking: {ducks:?}");
    assert!(shots > 0, "the replay fires: {lines:?}");
    assert!(
        ducks
            .iter()
            .any(|l| l.starts_with("duck ambience -6 frame ")),
        "a shot ducks the bed all the way: {ducks:?}"
    );
    assert!(
        ducks
            .iter()
            .any(|l| l.starts_with("duck ambience 0 frame ")),
        "and lets it go: {ducks:?}"
    );
}
