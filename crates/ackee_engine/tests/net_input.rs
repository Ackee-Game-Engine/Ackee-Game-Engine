//! Networked input over the loopback: a client's commands reach the server's script for
//! the entity it owns, missing commands are repeated, and the client clock stays ahead.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LocalView, LoopbackHub, NetRole, Owner, PeerId, Replicated};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::platform::{Input, KeyCode};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Mine"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
    (id: Some(2), name: Some("Theirs"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
])"#;

const INPUT_MAP: &str = r#"(
    actions: { "Jump": [Key(Space)], "Menu": [Key(Escape)] },
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)]) },
    networked: (actions: ["Jump"], axes: ["MoveRight"]),
)"#;

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_net_input_{}_{test}", std::process::id()));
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

fn property(world: &World, entity: Entity, name: &str) -> PropertyValue {
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, "probe_rust.Mover", name)
        .unwrap()
}

fn x_of(world: &World, name: &str) -> f32 {
    world
        .get::<Transform>(find(world, name))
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
fn a_clients_input_drives_the_entity_it_owns_on_the_server() {
    let dir = assets("owned");
    let hub = LoopbackHub::with_seed(3);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    // Client 1 owns "Mine"; "Theirs" stays the server's.
    let mine = find(server.world(), "Mine");
    server
        .world_mut()
        .get_mut::<Replicated>(mine)
        .unwrap()
        .owner = Owner::Client(PeerId(1));

    for _ in 0..10 {
        step_all(&mut [&mut server, &mut client]);
    }
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );

    // Hold D and tap Space on the client.
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::KeyD, true);
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::Space, true);
    client.world_mut().insert_resource(LocalView {
        yaw: 0.5,
        pitch: -0.25,
    });
    step_all(&mut [&mut server, &mut client]);
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::Space, false);
    for _ in 0..60 {
        step_all(&mut [&mut server, &mut client]);
    }
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::KeyD, false);
    for _ in 0..30 {
        step_all(&mut [&mut server, &mut client]);
    }

    // The server's "Mine" moved by the client's axis; "Theirs" did not (no local key on
    // the server, and the client's keys are not its).
    let world = server.world();
    let moved = x_of(world, "Mine");
    assert!(
        (1.5..=2.5).contains(&moved),
        "moved {moved} m at 2 m/s for about a second"
    );
    assert_eq!(x_of(world, "Theirs"), 0.0);
    assert_eq!(
        property(world, mine, "jumps"),
        PropertyValue::I32(1),
        "one press, not repeated"
    );
    let session = world.resource::<ServerSession>().unwrap();
    let (hits, misses) = session.input_stats(PeerId(1)).unwrap();
    assert!(hits > 60, "hits {hits}");
    assert!(
        misses < 10,
        "misses {misses} (with a perfect link the command for a tick is there)"
    );
    let view = session.view_of(PeerId(1)).unwrap();
    assert!(
        (view.yaw - 0.5).abs() < 0.001 && (view.pitch + 0.25).abs() < 0.001,
        "{view:?}"
    );

    // The client's copy follows through snapshots, and its clock runs ahead of the server.
    let client_world = client.world();
    let client_session = client_world.resource::<ClientSession>().unwrap();
    assert!((x_of(client_world, "Mine") - moved).abs() < 0.01);
    let client_tick = client_session.clock().unwrap().tick;
    let server_tick = session.session.tick();
    assert!(
        client_tick > server_tick,
        "client {client_tick} ahead of server {server_tick}"
    );
    assert!(
        client_tick - server_tick <= 6,
        "not too far: {client_tick} vs {server_tick}"
    );
    assert!(client_session.stats.input_acks > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lost_input_packets_repeat_the_last_command() {
    let dir = assets("lossy");
    let hub = LoopbackHub::with_seed(8);
    let mut server = game(&dir);
    let mut client = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(
        client.world_mut(),
        hub.client_with_conditions(ackee_engine::net::NetworkConditions {
            latency: std::time::Duration::from_millis(100),
            jitter: std::time::Duration::from_millis(20),
            loss: 0.3,
            ..ackee_engine::net::NetworkConditions::PERFECT
        }),
    )
    .unwrap();
    let mine = find(server.world(), "Mine");
    server
        .world_mut()
        .get_mut::<Replicated>(mine)
        .unwrap()
        .owner = Owner::Client(PeerId(1));
    // Joining takes a while over a slow, lossy link; then the clock needs to settle.
    let mut frames = 0;
    while !client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .session
        .is_joined()
    {
        step_all(&mut [&mut server, &mut client]);
        frames += 1;
        assert!(frames < 600, "never joined");
    }
    for _ in 0..60 {
        step_all(&mut [&mut server, &mut client]);
    }
    client
        .world_mut()
        .resource_mut::<Input>()
        .unwrap()
        .set_key(KeyCode::KeyD, true);
    let (hits_before, misses_before) = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .input_stats(PeerId(1))
        .unwrap();
    for _ in 0..120 {
        step_all(&mut [&mut server, &mut client]);
    }
    let world = server.world();
    let moved = x_of(world, "Mine");
    assert!(moved > 2.5, "kept moving through lost packets: {moved}");
    let session = world.resource::<ServerSession>().unwrap();
    let (hits, misses) = session.input_stats(PeerId(1)).unwrap();
    let (hits, misses) = (hits - hits_before, misses - misses_before);
    assert!(
        hits > misses,
        "hits {hits} misses {misses}: eight commands a packet cover 30% loss"
    );
    let clock = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .clock()
        .unwrap()
        .tick;
    let lead = clock as i64 - session.session.tick() as i64;
    assert!(
        (2..=14).contains(&lead),
        "the client runs ahead by the delay plus a little: {lead}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
