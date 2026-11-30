//! Phase 26 over the loopback: a data component's replicated fields go from server to client
//! like a behaviour's properties, and an entity a predicted system moves reconciles after a
//! surprise as one a behaviour moves does.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::net::{LoopbackHub, NetRole, Owner, PeerId, Replicated};
use ackee_engine::netplay::{ClientSession, start_client, start_server};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Name;

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Camera"), camera: Some(())),
    (id: Some(2), name: Some("Mover"), replicated: Some((predict: Owner)),
     components: [(type: "data_rust.Velocity", properties: {"value": [1.0, 0.0, 0.0]})]),
    (id: Some(3), name: Some("Walker"), transform: (translation: (0.0, 0.0, 4.0)), replicated: Some((predict: Owner)),
     components: [(type: "data_rust.Walker", properties: {"velocity": [1.0, 0.0, 0.0]})]),
    (id: Some(4), name: Some("Patient"), replicated: Some(()),
     components: [(type: "data_rust.Health")]),
])"#;

fn assets(test: &str) -> PathBuf {
    let dir = support::scratch("net_data", test);
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.load_module(support::rust_module("data_rust")).unwrap();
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

fn x_of(world: &World, name: &str) -> f32 {
    world
        .get::<Transform>(find(world, name))
        .unwrap()
        .translation
        .x
}

fn step_all(server: &mut Simulation, client: &mut Simulation) {
    server.step().unwrap();
    client.step().unwrap();
}

/// A server and a joined client that owns the mover and the walker.
fn session(dir: &Path) -> (Simulation, Simulation) {
    let hub = LoopbackHub::with_seed(26);
    let mut server = game(dir);
    let mut client = game(dir);
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    start_client(client.world_mut(), hub.client()).unwrap();
    for name in ["Mover", "Walker"] {
        let entity = find(server.world(), name);
        server
            .world_mut()
            .get_mut::<Replicated>(entity)
            .unwrap()
            .owner = Owner::Client(PeerId(1));
    }
    for _ in 0..20 {
        step_all(&mut server, &mut client);
    }
    assert!(
        client
            .world()
            .resource::<ClientSession>()
            .unwrap()
            .session
            .is_joined()
    );
    (server, client)
}

#[test]
fn a_data_components_replicated_fields_reach_the_client() {
    let dir = assets("replicates");
    let (mut server, mut client) = session(&dir);
    let patient = find(server.world(), "Patient");
    server
        .world_mut()
        .resource_scope::<ScriptHost, _>(|world, host| {
            host.set_property(
                world,
                patient,
                "data_rust.Health",
                "max",
                PropertyValue::F32(42.0),
            )
            .unwrap();
            // `hp` is not replicated: the client's stays its own.
            host.set_property(
                world,
                patient,
                "data_rust.Health",
                "hp",
                PropertyValue::F32(1.0),
            )
            .unwrap();
        });
    for _ in 0..10 {
        step_all(&mut server, &mut client);
    }
    let world = client.world();
    let host = world.resource::<ScriptHost>().unwrap();
    let patient = find(world, "Patient");
    assert_eq!(
        host.get_property(world, patient, "data_rust.Health", "max"),
        Some(PropertyValue::F32(42.0)),
        "the replicated field came across"
    );
    match host.get_property(world, patient, "data_rust.Health", "hp") {
        Some(PropertyValue::F32(hp)) => assert!(hp > 50.0, "the unreplicated field did not: {hp}"),
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_system_driven_entity_reconciles_as_a_behaviour_driven_one_does() {
    let dir = assets("reconciles");
    let (mut server, mut client) = session(&dir);
    for _ in 0..60 {
        step_all(&mut server, &mut client);
    }
    // Both predicted: ahead of the server by the same lead, since both move at 1 m/s.
    let lead = |client: &Simulation, server: &Simulation, name: &str| {
        x_of(client.world(), name) - x_of(server.world(), name)
    };
    let (mover_lead, walker_lead) = (
        lead(&client, &server, "Mover"),
        lead(&client, &server, "Walker"),
    );
    assert!(
        mover_lead > 0.01,
        "the system's entity is predicted ahead: {mover_lead}"
    );
    assert!(
        (mover_lead - walker_lead).abs() < 0.005,
        "mover {mover_lead}, walker {walker_lead}"
    );
    let before = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;

    // The server disagrees about both: each is moved a metre.
    for name in ["Mover", "Walker"] {
        let entity = find(server.world(), name);
        server
            .world_mut()
            .get_mut::<Transform>(entity)
            .unwrap()
            .translation
            .x += 1.0;
    }
    for _ in 0..90 {
        step_all(&mut server, &mut client);
    }
    let stats = client
        .world()
        .resource::<ClientSession>()
        .unwrap()
        .prediction_stats;
    assert!(
        stats.corrections > before.corrections,
        "the surprise was corrected: {stats:?}"
    );
    let (mover_lead, walker_lead) = (
        lead(&client, &server, "Mover"),
        lead(&client, &server, "Walker"),
    );
    assert!(
        mover_lead.abs() < 0.5,
        "the mover agrees with the server again: {mover_lead}"
    );
    // Re-simulated by its predicted system, it is ahead by the lead again (a system that did not
    // re-run would leave it where the server's snapshot put it, with no lead).
    assert!(
        mover_lead > 0.03,
        "the system re-ran in the re-simulation: lead {mover_lead}"
    );
    assert!(
        (mover_lead - walker_lead).abs() < 0.005,
        "and reconciled as the behaviour's entity did: mover {mover_lead}, walker {walker_lead}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
