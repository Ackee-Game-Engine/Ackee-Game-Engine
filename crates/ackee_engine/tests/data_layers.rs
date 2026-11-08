//! Phase 77d: data layers, switched while playing, kept by a save, and switched on a networked
//! server's clients on the same tick as on the server (over the loopback, headless).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::Simulation;
use ackee_engine::data_layers::{DataLayers, is_active, set_active};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::scene::{Name, SceneId};

fn assets(test: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/data-layers")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (id: Some(1), name: Some("World"),
             world_partition: Some((data_layers: [(name: "night", active: false), (name: "day")]))),
            (id: Some(2), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
             collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
            (id: Some(3), name: Some("Night lamp"), data_layer: Some("night"),
             transform: (translation: (2.0, 3.0, 0.0)),
             children: [(id: Some(4), name: Some("Lamp glow"), transform: (translation: (0.0, 0.5, 0.0)))]),
            (id: Some(5), name: Some("Market stall"), data_layer: Some("day"),
             transform: (translation: (-2.0, 0.0, 0.0))),
        ])"#,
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

fn find(world: &World, name: &str) -> Option<Entity> {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
}

#[test]
fn a_layer_comes_and_goes_with_its_ids_and_a_save_keeps_it() {
    let dir = assets("switch");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let world = sim.world_mut();
    assert!(find(world, "Night lamp").is_none() && find(world, "Lamp glow").is_none());
    assert!(find(world, "Market stall").is_some());
    assert_eq!(is_active(world, "night"), Some(false));
    assert!(
        !set_active(world, "nowhere", true),
        "not a layer the scene has"
    );

    assert!(set_active(world, "night", true));
    let lamp = find(world, "Night lamp").expect("the night's lamp is in");
    assert_eq!(world.get::<SceneId>(lamp), Some(&SceneId(3)));
    let glow = find(world, "Lamp glow").expect("with its child");
    assert_eq!(
        ackee_engine::scene::hierarchy::parent(world, glow),
        Some(lamp)
    );
    // Moved while it was on, then switched off and on again: where it had got to.
    world
        .insert(lamp, Transform::from_xyz(7.0, 3.0, 1.0))
        .unwrap();
    assert!(set_active(world, "night", false));
    assert!(find(world, "Night lamp").is_none() && find(world, "Lamp glow").is_none());
    assert!(set_active(world, "day", false));
    assert!(find(world, "Market stall").is_none());
    assert!(set_active(world, "night", true));
    let lamp = find(world, "Night lamp").unwrap();
    assert_eq!(
        world.get::<Transform>(lamp).unwrap().translation,
        Vec3::new(7.0, 3.0, 1.0)
    );
    assert_eq!(world.resource::<DataLayers>().unwrap().generation, 4);

    // A save holds the switches and what the layers that are off hold back.
    let saved = ackee_engine::game::capture_scene(world);
    let names: Vec<_> = saved
        .entities
        .iter()
        .filter_map(|e| e.name.clone())
        .collect();
    assert!(names.contains(&"Market stall".to_owned()), "{names:?}");
    let section = saved
        .entities
        .iter()
        .find_map(|e| e.world_partition.clone())
        .unwrap();
    assert_eq!(section.data_layer("night"), Some(true));
    assert_eq!(section.data_layer("day"), Some(false));
    // Loaded back: the lamp is in where it was, the stall still held back.
    ackee_engine::game::clear_scene(world);
    ackee_engine::game::spawn_scene(world, &saved, &dir).unwrap();
    let lamp = find(world, "Night lamp").expect("on after the load");
    assert_eq!(
        world.get::<Transform>(lamp).unwrap().translation,
        Vec3::new(7.0, 3.0, 1.0)
    );
    assert!(find(world, "Market stall").is_none());
    assert!(set_active(world, "day", true));
    assert!(find(world, "Market stall").is_some());
}

/// Server and client, stepped a frame each in turn until the client has joined.
fn session(dir: &Path, conditions: NetworkConditions, seed: u64) -> (Simulation, Simulation) {
    let hub = LoopbackHub::with_seed(seed);
    let mut server = game(dir);
    let mut client = game(dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client_with_conditions(conditions)).unwrap();
    for _ in 0..600 {
        server.step().unwrap();
        client.step().unwrap();
        if client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
            && client
                .world()
                .resource::<ClientSession>()
                .unwrap()
                .server_tick
                .is_some()
        {
            break;
        }
    }
    (server, client)
}

/// Runs a session in which the server switches the night on and then off, and checks every
/// client frame against what the server held at the tick that frame's world is at.
fn switch_and_follow(conditions: NetworkConditions, seed: u64) -> (u64, u64) {
    let dir = assets(&format!("net-{seed}"));
    let (mut server, mut client) = session(&dir, conditions, seed);
    let mut history: BTreeMap<u64, bool> = BTreeMap::new();
    let mut switched_on = None;
    let mut first_seen = None;
    for frame in 0..240 {
        if frame == 20 {
            assert!(set_active(server.world_mut(), "night", true));
        }
        if frame == 120 {
            assert!(set_active(server.world_mut(), "night", false));
        }
        // A client's own switch is refused: the server decides.
        assert!(!set_active(client.world_mut(), "day", false));
        server.step().unwrap();
        let tick = server
            .world()
            .resource::<ServerSession>()
            .unwrap()
            .session
            .tick();
        let on = find(server.world(), "Night lamp").is_some();
        history.insert(tick, on);
        if on && switched_on.is_none() {
            switched_on = Some(tick);
        }
        client.step().unwrap();
        let reached = client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .server_tick
            .unwrap();
        let client_on = find(client.world(), "Night lamp").is_some();
        if client_on && first_seen.is_none() {
            first_seen = Some(reached);
        }
        // Perfect: the same tick, always. Lossy: never early, and never on a tick the
        // server's lamp was not.
        if conditions == NetworkConditions::PERFECT {
            if let Some(&server_on) = history.get(&reached) {
                assert_eq!(
                    client_on, server_on,
                    "client frame {frame} at server tick {reached}"
                );
            }
        } else if client_on {
            assert!(
                switched_on.is_some_and(|t| reached >= t),
                "the client's lamp came before the server's"
            );
        }
        assert!(find(client.world(), "Market stall").is_some());
    }
    assert!(find(client.world(), "Night lamp").is_none(), "off again");
    let server_lamp = ackee_engine::scene::ids::entity_for_id(server.world(), 3);
    assert!(server_lamp.is_none());
    (switched_on.unwrap(), first_seen.unwrap())
}

#[test]
fn a_layer_switched_on_the_server_appears_on_its_client_on_the_same_tick() {
    // Every client frame was checked against the server at the tick it had reached; the lamp
    // first showed at a tick the server's had.
    let (on, seen) = switch_and_follow(NetworkConditions::PERFECT, 7);
    assert!(
        seen >= on && seen <= on + 1,
        "seen at {seen}, switched at {on}"
    );
}

#[test]
fn over_a_lossy_link_a_switch_is_never_early_and_always_arrives() {
    let lossy = NetworkConditions {
        latency: Duration::from_millis(60),
        jitter: Duration::from_millis(10),
        loss: 0.1,
        duplicate: 0.0,
        reorder: 0.0,
    };
    let (on, seen) = switch_and_follow(lossy, 11);
    assert!(seen >= on, "seen at {seen}, switched at {on}");
}

/// ABI 1.51: a switch gameplay asks for is answered at once and made at the end of the frame,
/// in order, by the game's own requests; a layer the scene lacks is refused, and a client's
/// switch is refused as `set_active` refuses it.
#[test]
fn a_switch_gameplay_asks_for_is_made_at_the_end_of_the_frame() {
    use ackee_engine::data_layers::{request_switch, requested_or_active};
    use ackee_engine::script_host::WorldPartitionApi;
    let dir = assets("requested");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let world = sim.world_mut();
    let bridge = ackee_engine::far_field_api::EngineWorldPartition;
    assert!(!bridge.set_data_layer(world, "nowhere", true));
    assert_eq!(bridge.data_layer(world, "nowhere"), None);
    assert!(bridge.set_data_layer(world, "night", true));
    assert!(request_switch(world, "day", false));
    assert!(request_switch(world, "day", true));
    assert_eq!(
        requested_or_active(world, "night"),
        Some(true),
        "answered at once"
    );
    assert_eq!(
        is_active(world, "night"),
        Some(false),
        "made at the frame's end"
    );
    assert!(find(world, "Night lamp").is_none());
    sim.step().unwrap();
    let world = sim.world_mut();
    assert_eq!(is_active(world, "night"), Some(true));
    assert!(find(world, "Night lamp").is_some(), "the lamp came in");
    assert!(
        find(world, "Market stall").is_some(),
        "off, then on again, in order"
    );
    assert_eq!(world.resource::<DataLayers>().unwrap().generation, 3);
    // A client's layers are the server's.
    world.insert_resource(NetRole::Client);
    assert!(!bridge.set_data_layer(world, "night", false));
}
