//! Networking from gameplay code over the loopback (ABI 1.7): a module sees its role and
//! ownership, gives entities away, spawns networked prefabs, calls RPCs through the
//! generated wrappers, hears about clients joining and leaving, and is notified when a
//! replicated property changes.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetId, NetRole, Owner, PeerId, Replicated};
use ackee_engine::netplay::{ClientSession, start_client, start_server, stop};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Player"), replicated: Some(()), components: [(type: "Netter", properties: {})]),
])"#;

const PAWN: &str =
    r#"(name: Some("Pawn"), replicated: Some(()), components: [(type: "Netter", properties: {})])"#;

const NETTER: &str = "probe_rust.Netter";

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_net_abi_{}_{test}", std::process::id()));
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("prefabs/pawn.ron"), PAWN).unwrap();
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

fn get(game: &Simulation, entity: Entity, field: &str) -> PropertyValue {
    let world = game.world();
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, entity, NETTER, field)
        .unwrap()
}

fn int(game: &Simulation, entity: Entity, field: &str) -> i32 {
    match get(game, entity, field) {
        PropertyValue::I32(v) => v,
        other => panic!("{field}: {other:?}"),
    }
}

fn call(
    game: &mut Simulation,
    entity: Entity,
    function: &str,
    args: &[PropertyValue],
) -> Option<PropertyValue> {
    let world = game.world_mut();
    world
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.call_function(world, entity, "Netter", function, args)
        })
        .unwrap_or_else(|error| panic!("{function}: {error}"))
}

/// What `query` reports: (mode, is_server, local_client, authority, controlled, owner).
fn query(game: &mut Simulation, entity: Entity) -> (u32, bool, u32, bool, bool, u32) {
    call(game, entity, "query", &[]);
    let u = |v| match v {
        PropertyValue::U32(x) => x,
        other => panic!("{other:?}"),
    };
    let b = |v| match v {
        PropertyValue::Bool(x) => x,
        other => panic!("{other:?}"),
    };
    (
        u(get(game, entity, "mode")),
        b(get(game, entity, "is_server")),
        u(get(game, entity, "local_client")),
        b(get(game, entity, "authority")),
        b(get(game, entity, "controlled")),
        u(get(game, entity, "owner")),
    )
}

fn step(games: &mut [&mut Simulation], frames: usize) {
    for _ in 0..frames {
        for game in games.iter_mut() {
            game.step().unwrap();
        }
    }
}

/// Steps both games, and what the server's (or the client's) event log recorded meanwhile.
fn watch_steps(
    server: &mut Simulation,
    client: &mut Simulation,
    frames: usize,
    watch_client: bool,
) -> Vec<(Option<Entity>, Vec<u8>)> {
    let mut seen = Vec::new();
    for _ in 0..frames {
        let cursor = |game: &Simulation| game.world().event_cursor();
        let before = (cursor(server), cursor(client));
        step(&mut [&mut *server, &mut *client], 1);
        let (game, from) = match watch_client {
            true => (&*client, before.1),
            false => (&*server, before.0),
        };
        seen.extend(
            game.world()
                .events_since(from)
                .map(|r| (r.entity, r.data.clone())),
        );
    }
    seen
}

#[test]
fn gameplay_code_plays_online_through_the_abi() {
    let dir = assets("abi");
    let hub = LoopbackHub::with_seed(13);
    let mut server = game(&dir);
    let mut client = game(&dir);
    step(&mut [&mut server, &mut client], 2);
    let server_player = find(server.world(), "Player");
    let client_player = find(client.world(), "Player");
    assert_eq!(
        query(&mut server, server_player),
        (0, false, 0, true, true, 0),
        "standalone before any session"
    );

    // What a system triggered by these would be given (ABI 1.58).
    server.world_mut().log_events("net.ClientConnected");
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::ListenServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    let joined = watch_steps(&mut server, &mut client, 30, false);
    assert_eq!(joined, [(None, [1u32, 0].map(u32::to_ne_bytes).concat())]);
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );

    // The server's gameplay heard the client join.
    assert_eq!(int(&server, server_player, "connected"), 1);
    assert_eq!(
        get(&server, server_player, "last_client"),
        PropertyValue::U32(1)
    );
    assert_eq!(
        query(&mut server, server_player),
        (2, true, 0, true, true, 0),
        "a listen server controls what no client owns"
    );
    assert_eq!(
        query(&mut client, client_player),
        (3, false, 1, false, false, 0)
    );

    // Gameplay on the server hands the player to the client.
    assert_eq!(
        call(&mut server, server_player, "give", &[PropertyValue::U32(1)]),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(
        server
            .world()
            .get::<Replicated>(server_player)
            .unwrap()
            .owner,
        Owner::Client(PeerId(1))
    );
    step(&mut [&mut server, &mut client], 10);
    assert_eq!(
        query(&mut client, client_player),
        (3, false, 1, false, true, 1),
        "the client controls its player now"
    );
    assert_eq!(
        query(&mut server, server_player),
        (2, true, 0, true, false, 1)
    );
    assert_eq!(
        call(&mut client, client_player, "give", &[PropertyValue::U32(0)]),
        Some(PropertyValue::Bool(false)),
        "only the server gives entities away"
    );

    // The client's gameplay calls a server RPC through the generated wrapper: it runs on
    // the server only.
    assert_eq!(
        call(
            &mut client,
            client_player,
            "send_ping",
            &[PropertyValue::I32(5)]
        ),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(int(&client, client_player, "pings"), 0);
    step(&mut [&mut server, &mut client], 5);
    assert_eq!(int(&server, server_player, "pings"), 1);
    assert_eq!(int(&server, server_player, "ping_total"), 5);
    // On the server the same wrapper runs the RPC right there.
    assert_eq!(
        call(
            &mut server,
            server_player,
            "send_ping",
            &[PropertyValue::I32(2)]
        ),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(int(&server, server_player, "pings"), 2);
    assert_eq!(int(&server, server_player, "ping_total"), 7);

    // A replicated property changes on the server: the client runs the notify function and
    // on_rep_notify; the server does not.
    server
        .world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.set_property(
                world,
                server_player,
                NETTER,
                "health",
                PropertyValue::I32(80),
            )
        })
        .unwrap();
    client
        .world_mut()
        .log_events(&format!("replicated.{NETTER}.health"));
    let changed = watch_steps(&mut server, &mut client, 10, true);
    assert_eq!(changed, [(Some(client_player), Vec::new())]);
    assert_eq!(
        get(&client, client_player, "health"),
        PropertyValue::I32(80)
    );
    assert_eq!(int(&client, client_player, "health_notices"), 1);
    assert_eq!(int(&client, client_player, "rep_notices"), 1);
    assert_eq!(
        get(&client, client_player, "notified_field"),
        PropertyValue::String("health".into())
    );
    assert_eq!(int(&server, server_player, "health_notices"), 0);
    step(&mut [&mut server, &mut client], 10);
    assert_eq!(
        int(&client, client_player, "health_notices"),
        1,
        "once per change, not per snapshot"
    );

    // The server spawns a networked pawn owned by the client.
    let Some(PropertyValue::Entity(bits)) = call(
        &mut server,
        server_player,
        "spawn",
        &[
            PropertyValue::String("prefabs/pawn.ron".into()),
            PropertyValue::U32(1),
        ],
    ) else {
        panic!("spawn returns an entity");
    };
    assert_ne!(bits, 0);
    step(&mut [&mut server, &mut client], 10);
    let pawn = find(server.world(), "Pawn");
    assert_eq!(pawn.to_bits(), bits);
    assert_eq!(
        server.world().get::<Replicated>(pawn).unwrap().owner,
        Owner::Client(PeerId(1))
    );
    let id = *server.world().get::<NetId>(pawn).unwrap();
    let client_pawn = client
        .world()
        .query_ref::<(Entity, &NetId)>()
        .find(|(_, n)| **n == id)
        .map(|(e, _)| e)
        .expect("the pawn reached the client");
    assert_eq!(
        query(&mut client, client_pawn),
        (3, false, 1, false, true, 1),
        "and belongs to it there"
    );

    // The client leaves; the server's gameplay hears it.
    server.world_mut().log_events("net.ClientDisconnected");
    stop(client.world_mut());
    let left = watch_steps(&mut server, &mut client, 30, false);
    assert_eq!(left, [(None, [1u32, 0].map(u32::to_ne_bytes).concat())]);
    assert_eq!(int(&server, server_player, "disconnected"), 1);
    assert_eq!(
        get(&server, server_player, "last_client"),
        PropertyValue::U32(1)
    );
    assert_eq!(
        query(&mut client, client_player).0,
        0,
        "the client is standalone again"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
