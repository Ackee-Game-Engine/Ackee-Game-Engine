//! RPCs over the loopback: server RPCs from the owning client run on the server, client
//! RPCs reach the owner, multicasts reach the clients the entity is relevant to, and
//! everything else is refused where it is made or where it arrives.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{
    Channel, LoopbackHub, NetId, NetRole, NetworkConditions, Owner, PeerId, Replicated, RpcCall,
    RpcSchema,
};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;
use ackee_engine::{ScriptError, Simulation};

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Runner"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
    (id: Some(2), name: Some("Crate"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
    (id: Some(3), name: Some("Far"), transform: (translation: (500.0, 0.0, 0.0)), replicated: Some((relevancy: Distance, distance: 10.0)), components: [(type: "Mover", properties: {})]),
    (id: Some(4), name: Some("Lossy"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
])"#;

const MOVER: &str = "probe_rust.Mover";

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_net_rpc_{}_{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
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

fn property(game: &Simulation, name: &str, field: &str) -> PropertyValue {
    let world = game.world();
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, find(world, name), MOVER, field)
        .unwrap()
}

fn int(game: &Simulation, name: &str, field: &str) -> i32 {
    match property(game, name, field) {
        PropertyValue::I32(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn float(game: &Simulation, name: &str, field: &str) -> f32 {
    match property(game, name, field) {
        PropertyValue::F32(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn set(game: &mut Simulation, name: &str, field: &str, value: PropertyValue) {
    let world = game.world_mut();
    let entity = find(world, name);
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.set_property(world, entity, MOVER, field, value)
            .unwrap()
    });
}

fn call(
    game: &mut Simulation,
    name: &str,
    function: &str,
    args: &[PropertyValue],
) -> Result<Option<PropertyValue>, ScriptError> {
    let world = game.world_mut();
    let entity = find(world, name);
    world.resource_scope::<ScriptHost, _>(|world, host| {
        host.call_function(world, entity, "Mover", function, args)
    })
}

fn step(games: &mut [&mut Simulation], frames: usize) {
    for _ in 0..frames {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
    }
}

fn server_stats(game: &Simulation) -> ackee_engine::net::RpcStats {
    game.world().resource::<ServerSession>().unwrap().rpc_stats
}

fn client_stats(game: &Simulation) -> ackee_engine::net::RpcStats {
    game.world().resource::<ClientSession>().unwrap().rpc_stats
}

#[test]
fn rpcs_run_where_their_flags_say_and_nowhere_else() {
    let dir = assets("routes");
    let hub = LoopbackHub::with_seed(5);
    let mut server = game(&dir);
    let mut a = game(&dir);
    let mut b = game(&dir);
    let mut c = game(&dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::ListenServer,
    )
    .unwrap();
    start_client(a.world_mut(), hub.client()).unwrap();
    start_client(b.world_mut(), hub.client()).unwrap();
    start_client(
        c.world_mut(),
        hub.client_with_conditions(NetworkConditions {
            latency: Duration::from_millis(80),
            jitter: Duration::from_millis(20),
            loss: 0.2,
            ..NetworkConditions::PERFECT
        }),
    )
    .unwrap();
    for (name, owner) in [("Runner", 1), ("Lossy", 3)] {
        let entity = find(server.world(), name);
        server
            .world_mut()
            .get_mut::<Replicated>(entity)
            .unwrap()
            .owner = Owner::Client(PeerId(owner));
    }
    step(&mut [&mut server, &mut a, &mut b, &mut c], 90);
    for (id, client) in [(1, &a), (2, &b), (3, &c)] {
        let session = &client.world().resource::<ClientSession>().unwrap().session;
        assert!(session.is_joined(), "client {id} joined");
        assert_eq!(session.client_id(), Some(PeerId(id)));
    }

    // A server RPC from the owner runs on the server only.
    assert_eq!(
        call(&mut a, "Runner", "boost", &[PropertyValue::F32(1.5)]).unwrap(),
        None
    );
    assert_eq!(
        int(&a, "Runner", "boosts"),
        0,
        "not run where it was called"
    );
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    assert_eq!(int(&server, "Runner", "boosts"), 1);
    assert_eq!(float(&server, "Runner", "boost_total"), 1.5);
    assert_eq!(int(&a, "Runner", "boosts"), 0);
    assert_eq!(client_stats(&a).sent, 1);
    assert_eq!(server_stats(&server).invoked, 1);

    // An unreliable one, with an entity argument that arrives as the server's entity.
    let crate_on_a = find(a.world(), "Crate");
    call(
        &mut a,
        "Runner",
        "ping",
        &[PropertyValue::Entity(crate_on_a.to_bits())],
    )
    .unwrap();
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    assert_eq!(int(&server, "Runner", "pings"), 1);
    assert_eq!(
        property(&server, "Runner", "pinged"),
        PropertyValue::Entity(find(server.world(), "Crate").to_bits())
    );

    // Refused where they are made: someone else's entity, and RPCs that are the server's.
    for (function, args) in [
        ("boost", vec![PropertyValue::F32(9.0)]),
        ("notice", vec![PropertyValue::I32(9)]),
        ("cheer", vec![]),
    ] {
        let result = call(&mut b, "Runner", function, &args);
        assert!(
            matches!(result, Err(ScriptError::CallDenied { .. })),
            "{function}: {result:?}"
        );
    }
    assert_eq!(client_stats(&b).denied, 3);
    assert_eq!(client_stats(&b).sent, 0);

    // Refused where they arrive: a forged call on an entity the caller does not own, and a
    // client RPC sent to the server.
    let schema = {
        let host = b.world().resource::<ScriptHost>().unwrap();
        RpcSchema::new(host.type_names().into_iter().flat_map(|name| {
            host.functions(&name)
                .into_iter()
                .map(move |f| (name.clone(), f))
                .collect::<Vec<_>>()
        }))
    };
    for (function, args) in [
        ("boost", vec![PropertyValue::F32(100.0)]),
        ("notice", vec![PropertyValue::I32(100)]),
    ] {
        let bytes = RpcCall {
            id: NetId(1),
            index: schema.index_of(MOVER, function).unwrap(),
            args,
            view_tick: None,
        }
        .encode(&schema, b.world())
        .unwrap();
        b.world_mut()
            .resource_mut::<ClientSession>()
            .unwrap()
            .session
            .transport_mut()
            .send(PeerId::SERVER, Channel::ReliableOrdered, &bytes)
            .unwrap();
    }
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    assert_eq!(
        int(&server, "Runner", "boosts"),
        1,
        "the forged boost did not run"
    );
    assert_eq!(int(&server, "Runner", "notices"), 0);
    assert_eq!(server_stats(&server).rejected, 2);

    // A client RPC reaches the owner only; on an entity the server owns it runs there.
    assert_eq!(
        call(&mut server, "Runner", "notice", &[PropertyValue::I32(5)]).unwrap(),
        None
    );
    call(&mut server, "Crate", "notice", &[PropertyValue::I32(2)]).unwrap();
    assert_eq!(
        int(&server, "Crate", "notices"),
        2,
        "the server's own entity"
    );
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    assert_eq!(int(&a, "Runner", "notices"), 5);
    assert_eq!(int(&server, "Runner", "notices"), 0);
    assert_eq!(int(&b, "Runner", "notices"), 0);

    // A multicast runs on the server and every client the entity is relevant to.
    call(&mut server, "Crate", "cheer", &[]).unwrap();
    call(&mut server, "Far", "cheer", &[]).unwrap();
    assert_eq!(int(&server, "Crate", "cheers"), 1);
    assert_eq!(int(&server, "Far", "cheers"), 1);
    step(&mut [&mut server, &mut a, &mut b, &mut c], 60);
    for client in [&a, &b, &c] {
        assert_eq!(int(client, "Crate", "cheers"), 1);
        assert_eq!(
            int(client, "Far", "cheers"),
            0,
            "out of every client's reach"
        );
    }

    // A server RPC called on the server runs there.
    call(&mut server, "Runner", "boost", &[PropertyValue::F32(0.5)]).unwrap();
    assert_eq!(int(&server, "Runner", "boosts"), 2);

    // Gameplay code sends its own RPC from a callback through the engine.
    set(&mut a, "Runner", "request_boost", PropertyValue::F32(2.0));
    set(&mut b, "Runner", "request_boost", PropertyValue::F32(2.0));
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    assert_eq!(int(&a, "Runner", "request_result"), 1);
    assert_eq!(int(&b, "Runner", "request_result"), -1, "not B's to call");
    assert_eq!(int(&server, "Runner", "boosts"), 3);
    assert_eq!(float(&server, "Runner", "last_boost"), 2.0);

    // Reliable RPCs over a lossy link all arrive, once each, in order.
    for amount in 1..=10 {
        call(
            &mut c,
            "Lossy",
            "boost",
            &[PropertyValue::F32(amount as f32)],
        )
        .unwrap();
        step(&mut [&mut server, &mut a, &mut b, &mut c], 1);
    }
    step(&mut [&mut server, &mut a, &mut b, &mut c], 120);
    assert_eq!(int(&server, "Lossy", "boosts"), 10);
    assert_eq!(float(&server, "Lossy", "boost_total"), 55.0);
    assert_eq!(float(&server, "Lossy", "last_boost"), 10.0);

    // A flood is cut off at the burst, and the allowance comes back with time.
    let before = int(&server, "Runner", "pings");
    let limited = server_stats(&server).rate_limited;
    let crate_on_a = PropertyValue::Entity(find(a.world(), "Crate").to_bits());
    for _ in 0..100 {
        call(&mut a, "Runner", "ping", std::slice::from_ref(&crate_on_a)).unwrap();
    }
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    let accepted = int(&server, "Runner", "pings") - before;
    assert!((40..=41).contains(&accepted), "accepted {accepted} of 100");
    assert_eq!(
        server_stats(&server).rate_limited - limited,
        100 - accepted as u64
    );
    step(&mut [&mut server, &mut a, &mut b, &mut c], 180);
    call(&mut a, "Runner", "ping", std::slice::from_ref(&crate_on_a)).unwrap();
    step(&mut [&mut server, &mut a, &mut b, &mut c], 5);
    assert_eq!(int(&server, "Runner", "pings"), before + accepted + 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn without_a_session_rpcs_are_plain_calls() {
    let dir = assets("solo");
    let mut solo = game(&dir);
    step(&mut [&mut solo], 2);
    assert_eq!(
        call(&mut solo, "Runner", "boost", &[PropertyValue::F32(1.0)]).unwrap(),
        None
    );
    call(&mut solo, "Runner", "notice", &[PropertyValue::I32(3)]).unwrap();
    call(&mut solo, "Runner", "cheer", &[]).unwrap();
    assert_eq!(int(&solo, "Runner", "boosts"), 1);
    assert_eq!(int(&solo, "Runner", "notices"), 3);
    assert_eq!(int(&solo, "Runner", "cheers"), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
