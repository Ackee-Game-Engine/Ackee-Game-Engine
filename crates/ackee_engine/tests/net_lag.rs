//! Lag compensation over the loopback: a client shoots at a moving target where its screen
//! shows it, and the server, which has the target somewhere else by then, still counts
//! the hit because it judges the shot against the world the client saw.

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{
    Channel, LoopbackHub, NetId, NetRole, NetworkConditions, Owner, PeerId, Replicated, RpcCall,
    RpcSchema,
};
use ackee_engine::netplay::{
    ClientSession, ServerSession, start_client, start_server, view_tick_of,
};
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Shooter"), replicated: Some(()), components: [(type: "Mover", properties: {})]),
    (id: Some(2), name: Some("Target"), transform: (translation: (10.0, 0.0, -20.0)), rigid_body: Some((kind: Kinematic)), collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)))), replicated: Some(())),
])"#;

const MOVER: &str = "probe_rust.Mover";
/// Metres per second the target crosses the line of fire at.
const TARGET_SPEED: f32 = 10.0;

fn assets(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee_net_lag_{}_{test}", std::process::id()));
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

fn property(game: &Simulation, field: &str) -> PropertyValue {
    let world = game.world();
    world
        .resource::<ScriptHost>()
        .unwrap()
        .get_property(world, find(world, "Shooter"), MOVER, field)
        .unwrap()
}

fn shots(game: &Simulation) -> i32 {
    match property(game, "shots") {
        PropertyValue::I32(v) => v,
        other => panic!("{other:?}"),
    }
}

fn target_z(game: &Simulation) -> f32 {
    let world = game.world();
    world
        .get::<Transform>(find(world, "Target"))
        .unwrap()
        .translation
        .z
}

/// Steps both, moving the server's target along +Z first.
fn step(server: &mut Simulation, client: &mut Simulation, moving: bool) {
    if moving {
        let world = server.world_mut();
        let target = find(world, "Target");
        world.get_mut::<Transform>(target).unwrap().translation.z += TARGET_SPEED / 60.0;
    }
    server.step().unwrap();
    client.step().unwrap();
}

#[test]
fn a_shot_at_what_the_client_saw_hits_on_the_server() {
    let dir = assets("hit");
    let hub = LoopbackHub::with_seed(9);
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
        hub.client_with_conditions(NetworkConditions {
            latency: Duration::from_millis(60),
            ..NetworkConditions::PERFECT
        }),
    )
    .unwrap();
    let shooter = find(server.world(), "Shooter");
    server
        .world_mut()
        .get_mut::<Replicated>(shooter)
        .unwrap()
        .owner = Owner::Client(PeerId(1));
    for _ in 0..90 {
        step(&mut server, &mut client, false);
    }
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );

    // The target crosses the line of fire; the client fires when its screen shows it there.
    let mut fired = false;
    for _ in 0..600 {
        step(&mut server, &mut client, true);
        if target_z(&client) >= 0.0 {
            let world = client.world_mut();
            let me = find(world, "Shooter");
            world.resource_scope::<ScriptHost, _>(|world, host| {
                host.call_function(
                    world,
                    me,
                    "Mover",
                    "shoot",
                    &[PropertyValue::Vec3([1.0, 0.0, 0.0])],
                )
                .unwrap();
            });
            fired = true;
            break;
        }
    }
    assert!(fired, "the target reached the line on the client");

    let mut waited = 0;
    while shots(&server) == 0 {
        step(&mut server, &mut client, true);
        waited += 1;
        assert!(waited < 60, "the shot reached the server");
    }
    // By the time the shot runs, the server's target is well past the line...
    let present = target_z(&server);
    assert!(present > 1.0, "the server has the target at z = {present}");
    let live =
        server
            .world()
            .resource::<Physics>()
            .unwrap()
            .raycast(Vec3::ZERO, Vec3::X, 100.0, None);
    assert!(live.is_none(), "a shot at the present misses: {live:?}");
    // ...and the shot still hit, judged where the client saw it.
    let target = find(server.world(), "Target");
    assert_eq!(
        property(&server, "shot_hit"),
        PropertyValue::Entity(target.to_bits())
    );
    match property(&server, "shot_distance") {
        PropertyValue::F32(d) => assert!((d - 9.5).abs() < 0.05, "hit the near face: {d}"),
        other => panic!("{other:?}"),
    }
    let stats = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .lag_stats;
    assert_eq!(stats.rewinds, 1);
    assert_eq!(stats.clamped, 0);
    assert!(
        (6.0..14.0).contains(&stats.last_ticks_back),
        "rewound {} ticks",
        stats.last_ticks_back
    );
    assert!(
        server
            .world()
            .resource::<Physics>()
            .unwrap()
            .rewound_poses()
            .is_empty(),
        "the present is back for everything else"
    );

    // Input commands say what the client was showing too.
    let now = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .session
        .tick() as f64;
    let view = view_tick_of(server.world(), PeerId(1)).expect("the command carries a view");
    assert!(view < now && view > now - 30.0, "view tick {view} at {now}");

    // A client claiming to have seen the distant past gets a quarter second at most. Let the
    // target get well away first, so that even a quarter second ago it was off the line.
    for _ in 0..60 {
        step(&mut server, &mut client, true);
    }
    let schema = {
        let host = client.world().resource::<ScriptHost>().unwrap();
        let mut functions = Vec::new();
        for name in host.type_names() {
            for f in host.functions(&name) {
                functions.push((name.clone(), f));
            }
        }
        RpcSchema::new(functions)
    };
    let bytes = RpcCall {
        id: NetId(1),
        index: schema.index_of(MOVER, "shoot").unwrap(),
        args: vec![PropertyValue::Vec3([1.0, 0.0, 0.0])],
        view_tick: Some(1.0),
    }
    .encode(&schema, client.world())
    .unwrap();
    client
        .world_mut()
        .resource_mut::<ClientSession>()
        .unwrap()
        .session
        .transport_mut()
        .send(PeerId::SERVER, Channel::ReliableOrdered, &bytes)
        .unwrap();
    for _ in 0..30 {
        step(&mut server, &mut client, true);
    }
    assert_eq!(shots(&server), 2);
    let stats = server
        .world()
        .resource::<ServerSession>()
        .unwrap()
        .lag_stats;
    assert_eq!(stats.rewinds, 2);
    assert_eq!(stats.clamped, 1);
    assert_eq!(stats.last_ticks_back, 15.0, "the whole history and no more");
    assert_eq!(
        property(&server, "shot_hit"),
        PropertyValue::Entity(0),
        "a quarter second ago the target was already past"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
