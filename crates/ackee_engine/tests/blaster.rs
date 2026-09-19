//! Ackee Blaster, the 2D sample: shooting, losing and restarting, and the same outcome in
//! both languages.
//!
//! Builds `samples/blaster_rust` and `samples/blaster_cpp` and simulates each without a GPU.

mod support;

use std::path::PathBuf;

use ackee_engine::game::GameReport;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};

fn assets() -> PathBuf {
    support::root().join("samples/blaster_assets")
}

fn replay() -> InputRecording {
    InputRecording::load(&assets().join("replays/play.ron")).unwrap()
}

/// No input until game over, then R to restart.
fn idle_then_restart(restart_frame: u32) -> InputRecording {
    InputRecording {
        events: vec![
            KeyEvent {
                frame: u64::from(restart_frame),
                key: KeyCode::KeyR,
                down: true,
            },
            KeyEvent {
                frame: u64::from(restart_frame) + 2,
                key: KeyCode::KeyR,
                down: false,
            },
        ],
        ..Default::default()
    }
}

fn count(report: &GameReport, sound: &str) -> usize {
    report.sounds.iter().filter(|s| *s == sound).count()
}

#[test]
fn rust_blaster_shoots_asteroids() {
    let dir = support::scratch("blaster", "rust_play");
    let report = support::simulate(
        &support::rust_module("blaster_rust"),
        &assets(),
        replay(),
        900,
        &dir,
    );
    assert!(report.globals["score"] >= 50.0, "{report:?}");
    assert_eq!(report.globals["lives"], 3.0);
    assert_eq!(report.globals["game_over"], 0.0);
    assert!(
        count(&report, "sounds/laser.wav") > 40,
        "firing the whole time"
    );
    assert_eq!(
        count(&report, "sounds/explode.wav") as f64 * 10.0,
        report.globals["score"],
        "ten points per explosion"
    );
    assert!(
        dir.join("start.ron").is_file(),
        "the HUD saved the starting state"
    );
}

#[test]
fn asteroids_end_the_game_and_restart_restores_it() {
    let module = support::rust_module("blaster_rust");
    let dir = support::scratch("blaster", "rust_restart");
    let over = support::simulate(&module, &assets(), idle_then_restart(1_000_000), 1500, &dir);
    assert_eq!(over.globals["game_over"], 1.0, "{over:?}");
    assert_eq!(over.globals["lives"], 0.0);
    assert_eq!(count(&over, "sounds/hit.wav"), 3);
    assert!(over.positions["Ship"].y < -30.0, "the ship is gone");

    let restarted = support::simulate(&module, &assets(), idle_then_restart(1600), 1620, &dir);
    assert_eq!(restarted.globals["game_over"], 0.0, "{restarted:?}");
    assert_eq!(restarted.globals["lives"], 3.0);
    assert!(
        (restarted.positions["Ship"].y + 6.0).abs() < 0.01,
        "back at the start"
    );
}

/// The recorded replay is compared through `samples/parity.toml` (`tests/parity.rs`); this
/// adds losing every life and restarting.
#[test]
fn cpp_and_rust_blaster_lose_and_restart_identically() {
    let Some(cpp) = support::cpp_module("blaster_cpp") else {
        return;
    };
    let rust = support::rust_module("blaster_rust");
    let recording = idle_then_restart(1600);
    let rust_dir = support::scratch("blaster", "parity_rust_idle");
    let cpp_dir = support::scratch("blaster", "parity_cpp_idle");
    let rust_report = support::simulate(&rust, &assets(), recording.clone(), 1700, &rust_dir);
    let cpp_report = support::simulate(&cpp, &assets(), recording, 1700, &cpp_dir);
    std::fs::write(rust_dir.join("report.json"), rust_report.to_json()).unwrap();
    std::fs::write(cpp_dir.join("report.json"), cpp_report.to_json()).unwrap();
    assert_eq!(
        cpp_report.to_json(),
        rust_report.to_json(),
        "identical outcomes"
    );
}
