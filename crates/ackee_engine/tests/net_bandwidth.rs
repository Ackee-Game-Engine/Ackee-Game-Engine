//! The net_arena sample's bandwidth: a dedicated server and sixteen bot clients, each strafing
//! back and forth, turning and shooting, send each other at most 64 kbit/s per client, both
//! ways, measured by the transport once play is under way.

mod support;

use ackee_engine::net::{LoopbackHub, NetRole, NetworkConditions};
use ackee_engine::netplay::{ClientSession, ServerSession, start_client, start_server};
use ackee_engine::platform::KeyCode;

use support::arena::{self, Script};

const BOTS: u64 = 16;
/// Bytes a second in 64 kbit/s.
const BUDGET: f32 = 64_000.0 / 8.0;
/// When the bots start and how long the match runs.
const START: u64 = 360;
const FRAMES: usize = 1500;

/// Bot `index`: strafes one way and back every two seconds, turns a little either side, and
/// shoots twice a second, each on its own phase so they are never in step.
fn bot(index: u64) -> Script {
    let mut script = Script::default();
    let phase = index * 7;
    let mut tick = START + phase;
    while tick < START + FRAMES as u64 {
        script = script
            .hold(KeyCode::KeyA, tick, 60)
            .hold(KeyCode::KeyD, tick + 60, 60)
            .hold(KeyCode::ArrowLeft, tick + 10, 15)
            .hold(KeyCode::ArrowRight, tick + 70, 15);
        for shot in 0..4 {
            script = script.tap(KeyCode::Space, tick + 5 + shot * 30);
        }
        tick += 120;
    }
    script
}

#[test]
fn sixteen_bots_stay_within_64_kbit_per_client() {
    let module = support::rust_module("net_arena_rust");
    let net = arena::project_net();
    let hub = LoopbackHub::with_seed(29);
    let mut server = arena::game(&module, "bandwidth_server", net.clone());
    start_server(
        server.world_mut(),
        hub.server().unwrap(),
        NetRole::DedicatedServer,
    )
    .unwrap();
    let mut clients = Vec::new();
    for index in 0..BOTS {
        let mut client = arena::game(&module, &format!("bandwidth_{index}"), net.clone());
        start_client(
            client.world_mut(),
            hub.client_with_conditions(NetworkConditions::PERFECT),
        )
        .unwrap();
        bot(index).install(&mut client);
        clients.push(client);
    }

    let mut most = (0.0f32, 0.0f32);
    for frame in 0..FRAMES {
        server.step().unwrap();
        for client in &mut clients {
            client.step().unwrap();
        }
        // Sample once a second, after everyone has been playing for a while.
        if frame < START as usize + 120 || frame % 60 != 0 {
            continue;
        }
        let session = server.world().resource::<ServerSession>().unwrap();
        let peers = session.session.clients();
        assert_eq!(peers.len(), BOTS as usize, "every bot stays connected");
        for peer in peers {
            let stats = session.session.transport().stats(peer).unwrap();
            most.0 = most.0.max(stats.bytes_sent_per_sec);
            most.1 = most.1.max(stats.bytes_received_per_sec);
        }
    }
    println!(
        "most to one client: {:.1} kbit/s, most from one client: {:.1} kbit/s",
        most.0 * 8.0 / 1000.0,
        most.1 * 8.0 / 1000.0
    );
    assert!(most.0 <= BUDGET, "server to client: {} bytes/s", most.0);
    assert!(most.1 <= BUDGET, "client to server: {} bytes/s", most.1);

    // They really played: every bot has sixteen players in view and shots were fired.
    let session = server.world().resource::<ServerSession>().unwrap();
    assert!(session.rpc_stats.invoked > 100, "{:?}", session.rpc_stats);
    for client in &clients {
        assert_eq!(arena::players(client.world()).len(), BOTS as usize);
        let session = client.world().resource::<ClientSession>().unwrap();
        assert!(session.session.is_joined());
        assert!(session.interpolation_stats.interpolated > 1000);
    }
}
