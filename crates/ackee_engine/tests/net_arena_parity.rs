//! The net_arena match between two bots (`support::arena::duel`) with every mix of languages:
//! a Rust server with Rust clients, C++ with C++, a C++ server with Rust clients and a Rust
//! server with C++ clients. Each machine's report (globals, named positions, sounds, ragdoll
//! poses) and the server's replicated state come out the same in all four.
//!
//! Skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod support;

use std::path::Path;

use ackee_engine::game::GameReport;
use ackee_engine::net::NetworkConditions;

use support::arena::{self, FRAMES, Match};

/// Every machine's report after the match, and the server's replicated state.
fn play(server: &Path, clients: &Path, label: &str) -> (Vec<String>, String) {
    let mut game = Match::start(
        server,
        clients,
        arena::project_net(),
        NetworkConditions::PERFECT,
        11,
        label,
    );
    for _ in 0..FRAMES {
        arena::step(&mut [&mut game.server, &mut game.a, &mut game.b]);
    }
    let reports = [&game.server, &game.a, &game.b]
        .map(|g| GameReport::capture(g.world()).to_json())
        .to_vec();
    let state = format!("{:?}", arena::state(game.server.world()));
    (reports, state)
}

#[test]
fn every_mix_of_languages_plays_the_same_match() {
    let Some(cpp) = support::cpp_module("net_arena_cpp") else {
        return;
    };
    let rust = support::rust_module("net_arena_rust");
    let (rust_reports, rust_state) = play(&rust, &rust, "rust_rust");
    // The match did something: the server saw a pickup, shots and a kill.
    assert!(
        rust_reports[0].contains("\"kills\": 1"),
        "{}",
        rust_reports[0]
    );
    assert!(
        rust_reports[0].contains("\"pickups\": 1"),
        "{}",
        rust_reports[0]
    );
    for (server, clients, label) in [
        (&cpp, &cpp, "cpp_cpp"),
        (&cpp, &rust, "cpp_rust"),
        (&rust, &cpp, "rust_cpp"),
    ] {
        let (reports, state) = play(server, clients, label);
        for (machine, (report, expected)) in ["server", "client A", "client B"]
            .iter()
            .zip(reports.iter().zip(&rust_reports))
        {
            assert_eq!(report, expected, "{label}: the {machine}'s report");
        }
        assert_eq!(state, rust_state, "{label}: the server's replicated state");
    }
}
