//! Networked play-in-editor, headless: one server and two clients in one process over the
//! loopback, the scene replicated to both, input for the focused client only, stats for
//! every world, and the scene back as it was after Stop.

use std::path::PathBuf;
use std::time::Duration;

use ackee_editor_core::{Editor, EditorOptions, NetPlayMode, NetPlaySettings, PlayState};
use ackee_engine::ecs::{Entity, World};
use ackee_engine::net::{NetRole, NetworkConditions};
use ackee_engine::netplay::ClientSession;
use ackee_engine::platform::{Input, KeyCode};
use ackee_engine::scene::{Name, Transform};

const LEVEL: &str = r#"(entities: [
    (id: Some(1), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (id: Some(2), name: Some("Crate"), transform: (translation: (0.0, 4.0, 0.0)), rigid_body: Some(()), collider: Some(()), replicated: Some((interpolate: false))),
])"#;

fn scene(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/net_pie")
        .join(test);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    dir.join("level.ron")
}

fn crate_y(world: &World) -> f32 {
    let entity: Entity = world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == "Crate")
        .map(|(e, _)| e)
        .expect("a crate");
    world.get::<Transform>(entity).unwrap().translation.y
}

#[test]
fn a_server_and_two_clients_play_the_scene_in_one_process() {
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(scene("dedicated")),
            ..Default::default()
        },
    )
    .unwrap();
    editor.net_play = NetPlaySettings {
        mode: NetPlayMode::DedicatedServer,
        clients: 2,
        conditions: NetworkConditions {
            latency: Duration::from_millis(50),
            jitter: Duration::from_millis(5),
            ..NetworkConditions::PERFECT
        },
    };
    editor.play();
    assert_eq!(editor.state(), PlayState::Playing);
    assert_eq!(editor.play_clients(), 2);
    assert_eq!(editor.play_client_label(1), Some("Client 2"));
    assert_eq!(
        editor.world().resource::<NetRole>(),
        Some(&NetRole::DedicatedServer)
    );

    for _ in 0..240 {
        editor.update(Duration::from_secs_f64(1.0 / 60.0));
        editor.end_frame();
    }

    // Both clients joined and hold the server's crate, which has landed.
    let server_y = crate_y(editor.world());
    assert!((server_y - 0.5).abs() < 0.05, "server crate at {server_y}");
    for index in 0..2 {
        let world = editor.play_client_world(index).unwrap();
        let session = world.resource::<ClientSession>().unwrap();
        assert!(session.session.is_joined(), "client {index} joined");
        assert_eq!(world.resource::<NetRole>(), Some(&NetRole::Client));
        let y = crate_y(world);
        assert!((y - server_y).abs() < 0.05, "client {index} crate at {y}");
    }

    // Stats for every world: the server with two clients, then each client.
    let stats = editor.net_stats();
    assert_eq!(stats.len(), 3, "{stats:?}");
    assert_eq!(stats[0].label, "Server");
    assert_eq!(stats[0].clients, 2);
    assert!(stats[0].snapshot_bytes > 0.0, "{:?}", stats[0]);
    for client in &stats[1..] {
        assert_eq!(client.role, NetRole::Client);
        assert!(client.connected);
        assert!(client.snapshot_bytes > 0.0, "{client:?}");
        assert!(
            client.rtt >= Duration::from_millis(40),
            "the simulated latency shows: {client:?}"
        );
    }

    // Input goes to the focused world only.
    editor.focus_play_client(Some(1));
    assert_eq!(editor.focused_play_client(), Some(1));
    editor
        .game_input_mut()
        .unwrap()
        .set_key(KeyCode::KeyD, true);
    let down = |world: &World| {
        world
            .resource::<Input>()
            .is_some_and(|input| input.key_down(KeyCode::KeyD))
    };
    assert!(down(editor.play_client_world(1).unwrap()));
    assert!(!down(editor.play_client_world(0).unwrap()));
    assert!(!down(editor.world()));
    editor.focus_play_client(None);
    assert!(editor.focused_play_client().is_none());

    // Stop: the clients are gone and the scene is as it was.
    editor.stop();
    assert_eq!(editor.state(), PlayState::Editing);
    assert_eq!(editor.play_clients(), 0);
    assert!(editor.net_stats().is_empty());
    assert!((crate_y(editor.world()) - 4.0).abs() < 1e-4);
    assert_eq!(
        editor.world().resource::<NetRole>(),
        Some(&NetRole::Standalone)
    );

    // Playing again, standalone, starts no clients.
    editor.net_play.mode = NetPlayMode::Standalone;
    editor.play();
    assert_eq!(editor.play_clients(), 0);
    editor.stop();
}

#[test]
fn a_listen_server_plays_with_its_clients() {
    let mut editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(scene("listen")),
            ..Default::default()
        },
    )
    .unwrap();
    editor.net_play = NetPlaySettings {
        mode: NetPlayMode::ListenServer,
        clients: 1,
        conditions: NetworkConditions::PERFECT,
    };
    editor.play();
    assert_eq!(editor.play_clients(), 1);
    assert_eq!(
        editor.world().resource::<NetRole>(),
        Some(&NetRole::ListenServer)
    );
    for _ in 0..60 {
        editor.update(Duration::from_secs_f64(1.0 / 60.0));
        editor.end_frame();
    }
    // Pausing pauses every world; a step advances them all.
    editor.pause();
    let server_tick = |editor: &Editor| {
        editor
            .world()
            .resource::<ackee_engine::netplay::ServerSession>()
            .unwrap()
            .session
            .tick()
    };
    let paused_at = server_tick(&editor);
    editor.update(Duration::from_secs_f64(1.0 / 60.0));
    assert_eq!(server_tick(&editor), paused_at);
    editor.step();
    assert_eq!(server_tick(&editor), paused_at + 1);
    let stats = editor.net_stats();
    assert_eq!(stats[0].role, NetRole::ListenServer);
    assert!(stats[1].connected);
    editor.stop();
    assert_eq!(editor.play_clients(), 0);
}
