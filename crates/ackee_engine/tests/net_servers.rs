//! Phase 88 in the engine, over the loopback with scene-only games (no module):
//! - 88d: a server records its session as a spectator would get it, and a client world plays
//!   the recording back, holding at every snapshot tick what a live client held, and seeking
//!   back and forth;
//! - 88c: packed snapshots change nothing a client holds, and a client that rejoins its seat
//!   goes on reading them; groups keep an entity from clients outside them; a dormant entity's
//!   changes wait for a flush; a soak with 64 thin clients (and an ignored measurement at 64
//!   and 128) times the server's tick;
//! - 88e: an anti-cheat service's messages travel the session, and the server disconnects the
//!   client its service says to.

mod support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::replay::NetRecording;
use ackee_engine::net::snapshot::EntityValues;
use ackee_engine::net::{
    Channel, Dormant, LoopbackHub, NetClient, NetConfig, NetEntityMap, NetGroups, NetId, NetRole,
    NetworkConditions, Owner, PeerId, Relevancy, Replicated, Transport, wire,
};
use ackee_engine::netplay::{
    self, ClientSession, RecordSettings, ServerSession, start_client, start_client_rejoining,
    start_server,
};
use ackee_engine::physics::CollisionLayers;
use ackee_engine::platform_services::anti_cheat::TestAntiCheat;
use ackee_engine::prelude::*;
use ackee_engine::scene::{Name, Transform};

/// A floor, three crates that fall and settle, and `props` replicated markers in a ring.
fn level(props: usize) -> String {
    let mut entities = vec![
        r#"(id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (60.0, 0.5, 60.0)))))"#.to_owned(),
    ];
    for (i, x) in [-2.0f32, 0.0, 2.0].into_iter().enumerate() {
        entities.push(format!(
            r#"(id: Some({}), name: Some("Crate{i}"), transform: (translation: ({x}, {}, 0.0)), rigid_body: Some(()), collider: Some(()), replicated: Some((interpolate: false)))"#,
            2 + i,
            3.0 + i as f32 * 2.0
        ));
    }
    for i in 0..props {
        let angle = i as f32 * 0.37;
        let radius = 5.0 + (i % 50) as f32;
        entities.push(format!(
            r#"(id: Some({}), name: Some("Prop{i}"), transform: (translation: ({:.3}, 0.5, {:.3})), replicated: Some((relevancy: Distance, distance: 40.0, interpolate: false)))"#,
            100 + i,
            angle.cos() * radius,
            angle.sin() * radius
        ));
    }
    format!("(entities: [\n{}\n])", entities.join(",\n"))
}

fn assets(name: &str, props: usize) -> PathBuf {
    let dir = support::scratch("net_servers", name);
    std::fs::write(dir.join("level.ron"), level(props)).unwrap();
    dir
}

fn game(dir: &Path, save: &str, net: NetConfig) -> Simulation {
    let mut app = App::new();
    app.set_fixed_delta(Some(net.tick_step()))
        .add_plugin(GamePlugin {
            assets: GameAssets {
                root: dir.to_owned(),
                scene: dir.join("level.ron"),
                save_dir: dir.join(save),
            },
            input_map: None,
            audio_output: false,
            hot_reload: false,
            physics_layers: CollisionLayers::default(),
            net,
        });
    app.into_simulation().unwrap()
}

fn net() -> NetConfig {
    NetConfig {
        snapshot_rate: 60,
        ..NetConfig::default()
    }
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn id_of(world: &World, name: &str) -> NetId {
    *world.get::<NetId>(find(world, name)).unwrap()
}

/// The replicated values a client holds for each named entity, and the snapshot tick.
fn held(game: &Simulation, names: &[&str]) -> Option<(u64, BTreeMap<String, EntityValues>)> {
    let world = game.world();
    let session = world.resource::<ClientSession>()?;
    let tick = session.snapshot_tick()?;
    let mut out = BTreeMap::new();
    for name in names {
        if let Some(values) = session.replicated_values(id_of(world, name)) {
            out.insert((*name).to_owned(), values.clone());
        }
    }
    Some((tick, out))
}

const CRATES: [&str; 3] = ["Crate0", "Crate1", "Crate2"];

#[test]
fn a_recorded_session_plays_back_as_a_live_client_saw_it_and_seeks() {
    let dir = assets("replay", 4);
    let hub = LoopbackHub::with_seed(88);
    let mut server = game(&dir, "server", net());
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    netplay::start_recording(
        server.world_mut(),
        RecordSettings {
            keyframe_interval: 30,
            window: None,
        },
        "level.ron",
    )
    .unwrap();
    let mut live = game(&dir, "live", net());
    start_client(live.world_mut(), hub.client()).unwrap();
    let mut seen: BTreeMap<u64, BTreeMap<String, EntityValues>> = BTreeMap::new();
    for _ in 0..240 {
        server.step().unwrap();
        live.step().unwrap();
        if let Some((tick, values)) = held(&live, &CRATES)
            && values.len() == CRATES.len()
        {
            seen.insert(tick, values);
        }
    }
    let recording = netplay::stop_recording(server.world_mut()).unwrap();
    assert!(seen.len() > 150, "the live client saw {} ticks", seen.len());
    assert!(
        recording.keyframe_ticks().len() >= 7,
        "{:?}",
        recording.keyframe_ticks()
    );
    // Through bytes, as a file would carry it.
    let recording = NetRecording::decode(&recording.encode()).unwrap();
    let (first, last) = (
        recording.first_tick().unwrap(),
        recording.last_tick().unwrap(),
    );

    let mut replay = game(&dir, "replay", net());
    netplay::start_replay(replay.world_mut(), recording.clone()).unwrap();
    let mut compared = 0;
    for _ in 0..260 {
        replay.step().unwrap();
        if let Some((tick, values)) = held(&replay, &CRATES)
            && let Some(live_values) = seen.get(&tick)
        {
            assert_eq!(&values, live_values, "at tick {tick}");
            compared += 1;
        }
    }
    assert!(compared > 150, "compared {compared} ticks");
    assert!(netplay::replay_state(replay.world()).unwrap().finished);

    // Back to a tick in the middle, then on again: the same values.
    for target in [first + 70, first + 20, last - 15] {
        netplay::replay_seek(replay.world_mut(), target).unwrap();
        // Seeking pauses nothing: stop the clock to look at the target.
        replay
            .world_mut()
            .resource_mut::<netplay::NetReplay>()
            .unwrap()
            .speed = 0.0;
        for _ in 0..3 {
            replay.step().unwrap();
        }
        let (tick, values) = held(&replay, &CRATES).unwrap();
        assert_eq!(tick, target, "showing the target");
        assert_eq!(
            Some(&values),
            seen.get(&tick),
            "at tick {tick} after seeking"
        );
        replay
            .world_mut()
            .resource_mut::<netplay::NetReplay>()
            .unwrap()
            .speed = 1.0;
    }
    netplay::stop_replay(replay.world_mut());
    assert!(replay.world().resource::<ClientSession>().is_none());

    // A killcam: only the last second, which still plays from its first keyframe.
    let mut server = game(&dir, "killcam", net());
    let hub = LoopbackHub::with_seed(89);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    netplay::start_recording(
        server.world_mut(),
        RecordSettings {
            keyframe_interval: 20,
            window: Some(60),
        },
        "level.ron",
    )
    .unwrap();
    for _ in 0..300 {
        server.step().unwrap();
    }
    let window = netplay::stop_recording(server.world_mut()).unwrap();
    let keyframes = window.keyframe_ticks();
    assert!(
        window.first_tick().unwrap() + 100 >= window.last_tick().unwrap(),
        "{:?} to {:?}",
        window.first_tick(),
        window.last_tick()
    );
    let mut killcam = game(&dir, "killcam_view", net());
    netplay::start_replay(killcam.world_mut(), window).unwrap();
    for _ in 0..90 {
        killcam.step().unwrap();
    }
    let (tick, values) = held(&killcam, &CRATES).unwrap();
    assert!(tick >= keyframes[0], "{tick}");
    assert_eq!(values.len(), 3);
}

/// Steps a server and its clients until every client has joined.
fn join_all(server: &mut Simulation, clients: &mut [Simulation]) {
    for _ in 0..30 {
        server.step().unwrap();
        for client in clients.iter_mut() {
            client.step().unwrap();
        }
    }
    let joined = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .session
        .clients()
        .len();
    assert_eq!(joined, clients.len());
}

#[test]
fn packed_snapshots_groups_and_dormancy_in_a_session() {
    let dir = assets("scale", 60);
    let run = |compress: bool| {
        ackee_engine::core::cvar::set(
            "net.compression",
            if compress { "true" } else { "false" },
            ackee_engine::core::cvar::Source::CommandLine,
        )
        .unwrap();
        let hub = LoopbackHub::with_seed(7);
        let mut server = game(&dir, if compress { "packed_s" } else { "plain_s" }, net());
        start_server(
            server.world_mut(),
            hub.server().unwrap(),
            NetRole::DedicatedServer,
        )
        .unwrap();
        let mut clients = vec![game(
            &dir,
            if compress { "packed_c" } else { "plain_c" },
            net(),
        )];
        start_client(clients[0].world_mut(), hub.client()).unwrap();
        join_all(&mut server, &mut clients);
        for _ in 0..120 {
            server.step().unwrap();
            clients[0].step().unwrap();
        }
        let session = server.world().resource::<ServerSession>().unwrap();
        let bytes = session.stats.snapshot_bytes;
        let peer = session.session.clients()[0];
        let sent = session.session.transport().stats(peer).unwrap();
        let state = held(&clients[0], &CRATES).unwrap().1;
        (state, bytes, sent.bytes_sent_per_sec)
    };
    let (plain, plain_bytes, _) = run(false);
    let (packed, packed_bytes, _) = run(true);
    ackee_engine::core::cvar::reset(
        "net.compression",
        ackee_engine::core::cvar::Source::CommandLine,
    )
    .unwrap();
    assert_eq!(plain, packed, "packing changes nothing a client holds");
    assert_eq!(
        plain_bytes, packed_bytes,
        "the snapshots built are the same"
    );

    // Groups and dormancy.
    let hub = LoopbackHub::with_seed(8);
    let mut server = game(&dir, "groups_s", net());
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    let mut clients = vec![game(&dir, "groups_a", net()), game(&dir, "groups_b", net())];
    for client in &mut clients {
        start_client(client.world_mut(), hub.client()).unwrap();
    }
    join_all(&mut server, &mut clients);
    let peers = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .session
        .clients();
    {
        let world = server.world_mut();
        let secret = find(world, "Prop0");
        world
            .insert(secret, NetGroups(NetGroups::group(3)))
            .unwrap();
        let sleeper = find(world, "Prop1");
        world.insert(sleeper, Dormant::default()).unwrap();
        // Seen from anywhere, so only the group and the sleep decide.
        for entity in [secret, sleeper] {
            world.get_mut::<Replicated>(entity).unwrap().relevancy = Relevancy::Always;
        }
        let session = world.resource_mut::<ServerSession>().unwrap();
        session.set_client_groups(peers[0], NetGroups::group(3));
    }
    // Asleep from here: the values it froze at are where it stands now.
    for _ in 0..10 {
        server.step().unwrap();
        for client in &mut clients {
            client.step().unwrap();
        }
    }
    // A fresh client learns of it only if it sees the group: the other's copy is the level's.
    let prop0 = id_of(server.world(), "Prop0");
    let prop1 = id_of(server.world(), "Prop1");
    let moved = |server: &mut Simulation, name: &str, x: f32| {
        let world = server.world_mut();
        let e = find(world, name);
        world.get_mut::<Transform>(e).unwrap().translation.x = x;
    };
    moved(&mut server, "Prop0", 7.5);
    moved(&mut server, "Prop1", 9.25);
    for _ in 0..60 {
        server.step().unwrap();
        for client in &mut clients {
            client.step().unwrap();
        }
    }
    let x_of = |game: &Simulation, id: NetId| -> Option<f32> {
        let world = game.world();
        let registry = world.resource::<ackee_engine::net::ReplicationRegistry>()?;
        let transform = registry.index_of("Transform")?;
        let field = registry.component(transform)?.field_index("translation")?;
        let session = world.resource::<ClientSession>()?;
        let values = session.replicated_values(id)?;
        let (_, fields) = values.iter().find(|(c, _)| *c == transform)?;
        match fields.get(field)? {
            ackee_engine::reflect::PropertyValue::Vec3(v) => Some(v[0]),
            _ => None,
        }
    };
    assert!(
        x_of(&clients[0], prop0).is_some_and(|x| (x - 7.5).abs() < 0.01),
        "the group's client follows it"
    );
    assert_eq!(
        server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .client_groups(peers[1]),
        0
    );
    let b_prop0 = x_of(&clients[1], prop0);
    assert!(
        b_prop0.is_none_or(|x| (x - 7.5).abs() > 0.01),
        "a client outside the group never hears of the move ({b_prop0:?})"
    );
    // The sleeper's move waits for a flush.
    for client in &clients {
        assert!(
            x_of(client, prop1).is_none_or(|x| (x - 9.25).abs() > 0.01),
            "a dormant entity's move waits"
        );
    }
    {
        let world = server.world_mut();
        let sleeper = find(world, "Prop1");
        world.get_mut::<Dormant>(sleeper).unwrap().flush();
    }
    for _ in 0..30 {
        server.step().unwrap();
        for client in &mut clients {
            client.step().unwrap();
        }
    }
    for client in &clients {
        assert!(
            x_of(client, prop1).is_some_and(|x| (x - 9.25).abs() < 0.01),
            "a flush sends it"
        );
    }
}

/// A client that lost its server and took its seat back reads what the server packs, as it
/// did over its first connection (Phase 88c): its snapshots go on arriving, and it holds what
/// a client that never left holds. (The connection a client rejoined over once went without
/// the unpacking its first one had. Every packed snapshot was dropped unread, so none was
/// acknowledged, so every snapshot after it was a whole one, packed again: the client saw the
/// spawns it was sent on arriving and nothing after them.)
#[test]
fn a_client_that_rejoins_goes_on_reading_packed_snapshots() {
    let dir = assets("rejoin", 60);
    let hub = LoopbackHub::with_seed(9);
    // Quiet links time out, as UDP's do.
    hub.set_timeout(Some(Duration::from_secs(3)));
    let mut server = game(&dir, "server", net());
    // Every prop goes to every client, so a whole snapshot is a large one.
    for (_, replicated) in server.world_mut().query::<(Entity, &mut Replicated)>() {
        replicated.relevancy = Relevancy::Always;
    }
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    // Which the server packs: a connection that unpacks nothing, and so acknowledges nothing,
    // is sent whole snapshots, packed.
    let mut probe = ThinClient::new(&server, &hub);
    let mut packed = 0;
    for _ in 0..30 {
        server.step().unwrap();
        probe.session.update(net().tick_step());
        while let Some(bytes) = probe
            .session
            .transport_mut()
            .receive(PeerId::SERVER, Channel::UnreliableSequenced)
        {
            packed += usize::from(wire::kind(&bytes) == Some(wire::PACKED));
        }
        probe.session.flush();
    }
    assert!(
        packed > 20,
        "whole snapshots of this level go packed: {packed}"
    );
    probe.session.disconnect();
    probe.session.flush();
    server.step().unwrap();
    let mut clients = vec![game(&dir, "stays", net()), game(&dir, "rejoins", net())];
    start_client(clients[0].world_mut(), hub.client()).unwrap();
    let again = hub.clone();
    start_client_rejoining(
        clients[1].world_mut(),
        hub.client(),
        Box::new(move || Ok(Box::new(again.client()) as Box<dyn Transport>)),
    )
    .unwrap();
    join_all(&mut server, &mut clients);
    let step = |server: &mut Simulation, clients: &mut [Simulation], frames: usize| {
        for _ in 0..frames {
            server.step().unwrap();
            for client in clients.iter_mut() {
                client.step().unwrap();
            }
        }
    };
    step(&mut server, &mut clients, 60);
    let client_id = |game: &Simulation| {
        let session = game.world().resource::<ClientSession>().unwrap();
        session.session.client_id().expect("joined")
    };
    let first = client_id(&clients[1]);

    // The cut: nothing passes either way, new connections included, until the link times out.
    let cut = NetworkConditions {
        loss: 1.0,
        ..NetworkConditions::PERFECT
    };
    hub.set_conditions(first, cut);
    hub.set_default_conditions(cut);
    step(&mut server, &mut clients, 300);
    let session = clients[1].world().resource::<ClientSession>().unwrap();
    assert!(session.reconnect.as_ref().unwrap().trying());

    // The line comes back, and the client with it, under a new id.
    hub.set_default_conditions(NetworkConditions::PERFECT);
    step(&mut server, &mut clients, 180);
    let session = clients[1].world().resource::<ClientSession>().unwrap();
    assert_eq!(session.reconnect.as_ref().unwrap().rejoins, 1);
    assert_ne!(client_id(&clients[1]), first);

    // What the server does now reaches it in snapshots: a prop the server moves, moves there
    // too.
    {
        let world = server.world_mut();
        let prop = find(world, "Prop0");
        world.get_mut::<Transform>(prop).unwrap().translation.x = 7.5;
    }
    step(&mut server, &mut clients, 30);
    let x_of = |game: &Simulation| {
        let world = game.world();
        world
            .get::<Transform>(find(world, "Prop0"))
            .unwrap()
            .translation
            .x
    };
    assert!(
        (x_of(&clients[0]) - 7.5).abs() < 0.01,
        "the client that stayed"
    );
    assert!(
        (x_of(&clients[1]) - 7.5).abs() < 0.01,
        "the client that rejoined follows the server again: {}",
        x_of(&clients[1])
    );
    let stayed = held(&clients[0], &CRATES).expect("snapshots");
    let rejoined = held(&clients[1], &CRATES).expect("snapshots since it rejoined");
    assert_eq!(rejoined, stayed, "and holds what the one that stayed holds");
    assert_eq!(rejoined.1.len(), 3);
}

/// A client that only joins and acknowledges snapshots: the load a player puts on a server's
/// replication without a world of its own.
struct ThinClient {
    session: NetClient,
}

impl ThinClient {
    fn new(server: &Simulation, hub: &LoopbackHub) -> Self {
        let net = server.world().resource::<ServerSession>().unwrap();
        Self {
            session: NetClient::new(hub.client(), net.session.schema_hash())
                .with_terrain_hash(net.session.terrain_hash()),
        }
    }

    fn step(&mut self, delta: Duration) -> usize {
        self.session.update(delta);
        let mut got = 0;
        let mut newest = None;
        for channel in Channel::ALL {
            while let Some(bytes) = self
                .session
                .transport_mut()
                .receive(PeerId::SERVER, channel)
            {
                if let Some((tick, _)) = ackee_engine::net::replay::snapshot_ticks(&bytes) {
                    newest = Some(newest.map_or(tick, |n: u64| n.max(tick)));
                    got += 1;
                } else if wire::kind(&bytes) == Some(wire::PACKED) {
                    got += 1;
                }
            }
        }
        if let Some(tick) = newest {
            let ack = ackee_engine::net::snapshot::encode_ack(tick);
            let _ = self
                .session
                .transport_mut()
                .send(PeerId::SERVER, Channel::Unreliable, &ack);
        }
        self.session.flush();
        got
    }
}

/// The server's tick with `clients` thin clients, each owning a player that moves every tick,
/// among `props` props: the median and 99th percentile in milliseconds.
fn soak(clients: usize, props: usize, frames: usize) -> (f64, f64) {
    let dir = assets(&format!("soak_{clients}"), props);
    ackee_engine::core::cvar::set(
        "net.compression",
        "false",
        ackee_engine::core::cvar::Source::CommandLine,
    )
    .unwrap();
    let hub = LoopbackHub::with_seed(clients as u64);
    let config = NetConfig {
        max_clients: clients as u32 + 1,
        snapshot_rate: 30,
        ..NetConfig::default()
    };
    let mut server = game(&dir, "server", config.clone());
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    // A crowd arriving at once is what the handshake limit turns away; the soak is about what
    // comes after.
    server
        .world_mut()
        .resource_mut::<ServerSession>()
        .unwrap()
        .session
        .set_handshake_limit(1000.0, 1000.0);
    let mut thin: Vec<ThinClient> = (0..clients)
        .map(|_| ThinClient::new(&server, &hub))
        .collect();
    let step = config.tick_step();
    // Handshakes are rate-limited, so a crowd takes a few seconds to get in.
    for _ in 0..1200 {
        server.step().unwrap();
        for client in &mut thin {
            client.step(step);
        }
        let joined = server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .clients()
            .len();
        if joined == clients {
            break;
        }
    }
    let peers = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .session
        .clients();
    assert_eq!(peers.len(), clients, "every thin client joined");
    // A player for each, owned by it.
    let players: Vec<Entity> = {
        let world = server.world_mut();
        peers
            .iter()
            .enumerate()
            .map(|(i, &peer)| {
                let entity = find(world, &format!("Prop{i}"));
                world.get_mut::<Replicated>(entity).unwrap().owner = Owner::Client(peer);
                entity
            })
            .collect()
    };
    let mut times = Vec::with_capacity(frames);
    let mut received = 0;
    for frame in 0..frames {
        {
            let world = server.world_mut();
            for (i, &player) in players.iter().enumerate() {
                let angle = i as f32 * 0.37 + frame as f32 * 0.03;
                let t = world.get_mut::<Transform>(player).unwrap();
                t.translation.x = angle.cos() * 30.0;
                t.translation.z = angle.sin() * 30.0;
            }
        }
        let started = Instant::now();
        server.step().unwrap();
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        for client in &mut thin {
            received += client.step(step);
        }
    }
    ackee_engine::core::cvar::reset(
        "net.compression",
        ackee_engine::core::cvar::Source::CommandLine,
    )
    .unwrap();
    assert!(
        received >= clients * frames / 4,
        "{received} snapshots for {clients} clients over {frames} frames"
    );
    let map = server.world().resource::<NetEntityMap>().unwrap();
    assert!(map.len() > props);
    times.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    let p99 = times[(times.len() * 99 / 100).min(times.len() - 1)];
    println!(
        "soak: {clients} clients, {props} props: tick median {median:.3} ms ({:.0} fps), \
         99th {p99:.3} ms ({:.0} fps)",
        1000.0 / median,
        1000.0 / p99
    );
    (median, p99)
}

/// Sixty-four clients join, each a moving player, and every one keeps getting snapshots.
/// The time is printed; the 4 ms the roadmap asks of a release build on a quiet machine is
/// [`soak_at_64_and_128_clients`]'s measurement, not this test's.
#[test]
fn sixty_four_clients_are_served_every_snapshot() {
    soak(64, 300, 240);
}

/// The roadmap's soak (Phase 88c): the server's tick at 64 and then 128 clients, against 4 ms
/// of its 16.7 ms. Run on a quiet machine: `cargo nextest run -p ackee_engine --release --test
/// net_servers --run-ignored only --no-capture`.
#[test]
#[ignore = "a measurement; run in release on a quiet machine"]
fn soak_at_64_and_128_clients() {
    for clients in [64, 128] {
        let (median, p99) = soak(clients, 1000, 1200);
        println!("{clients} clients: median {median:.3} ms, 99th {p99:.3} ms, budget 4 ms");
    }
}

#[test]
fn the_server_disconnects_the_client_its_anti_cheat_service_says_to() {
    let dir = assets("anti_cheat", 2);
    let hub = LoopbackHub::with_seed(23);
    let mut server = game(&dir, "server", net());
    netplay::use_anti_cheat_server(server.world_mut(), Box::new(TestAntiCheat::new(true)));
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    let mut clients = vec![game(&dir, "clean", net()), game(&dir, "modified", net())];
    netplay::use_anti_cheat_client(clients[0].world_mut(), Box::new(TestAntiCheat::new(true)));
    netplay::use_anti_cheat_client(clients[1].world_mut(), Box::new(TestAntiCheat::new(false)));
    for client in &mut clients {
        start_client(client.world_mut(), hub.client()).unwrap();
    }
    for _ in 0..120 {
        server.step().unwrap();
        for client in &mut clients {
            client.step().unwrap();
        }
    }
    let session = server.world().resource::<ServerSession>().unwrap();
    assert_eq!(
        session.session.clients().len(),
        1,
        "the modified client is gone"
    );
    assert_eq!(netplay::anti_cheat(server.world()).unwrap().kicks, 1);
    assert!(
        clients[0]
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );
    assert!(
        !netplay::anti_cheat(clients[1].world())
            .unwrap()
            .violations
            .is_empty()
    );
    // A session without a service sends no anti-cheat message at all.
    let hub = LoopbackHub::with_seed(24);
    let mut server = game(&dir, "plain", net());
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    let mut thin = ThinClient::new(&server, &hub);
    let mut kinds = Vec::new();
    for _ in 0..60 {
        server.step().unwrap();
        thin.session.update(Duration::from_millis(16));
        while let Some(bytes) = thin
            .session
            .transport_mut()
            .receive(PeerId::SERVER, Channel::ReliableOrdered)
        {
            kinds.push(wire::kind(&bytes));
        }
        thin.session.flush();
    }
    assert!(!kinds.contains(&Some(wire::ANTI_CHEAT)));
}

/// ABI 1.51's bridge: gameplay records a killcam's window, saves it and goes on recording; the
/// file plays in another world from the end of the frame gameplay asked in, and stops the same
/// way; a path out of the save directory is refused.
#[test]
fn gameplay_saves_a_killcam_window_and_plays_it_at_the_end_of_the_frame() {
    use ackee_engine::connection_api::EngineConnection;
    use ackee_script_host::ConnectionApi;

    let dir = assets("bridge", 2);
    let hub = LoopbackHub::with_seed(90);
    let mut server = game(&dir, "saves", net());
    let bridge = EngineConnection;
    assert!(
        !bridge.record_start(server.world_mut(), 20, 60),
        "not a server yet"
    );
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    assert!(bridge.record_start(server.world_mut(), 20, 60));
    assert!(
        !bridge.record_start(server.world_mut(), 20, 60),
        "already recording"
    );
    for _ in 0..150 {
        server.step().unwrap();
    }
    assert!(!bridge.record_save(server.world_mut(), "../out.acknrep"));
    assert!(!bridge.record_save(server.world_mut(), ""));
    assert!(bridge.record_save(server.world_mut(), "killcams/one.acknrep"));
    assert!(
        netplay::recording(server.world()).is_some(),
        "a window keeps recording"
    );
    let file = dir.join("saves").join("killcams").join("one.acknrep");
    let window = NetRecording::decode(&std::fs::read(&file).unwrap()).unwrap();
    assert!(window.first_tick().unwrap() + 100 >= window.last_tick().unwrap());

    let mut viewer = game(&dir, "saves", net());
    assert!(!bridge.replay_start(viewer.world_mut(), "killcams/none.acknrep"));
    assert!(bridge.replay_start(viewer.world_mut(), "killcams/one.acknrep"));
    assert!(!bridge.replay_start(viewer.world_mut(), "killcams/one.acknrep"));
    assert!(
        bridge.replay_state(viewer.world()).is_none(),
        "not until the frame ends"
    );
    viewer.step().unwrap();
    let state = bridge.replay_state(viewer.world()).unwrap();
    assert_eq!(state.first, window.first_tick().unwrap());
    assert_eq!(state.keyframes as usize, window.keyframe_ticks().len());
    for _ in 0..30 {
        viewer.step().unwrap();
    }
    assert!(bridge.replay_state(viewer.world()).unwrap().tick > state.first);
    bridge.replay_stop(viewer.world_mut());
    assert!(viewer.world().resource::<ClientSession>().is_some());
    viewer.step().unwrap();
    assert!(viewer.world().resource::<ClientSession>().is_none());
    assert!(bridge.replay_state(viewer.world()).is_none());
}
