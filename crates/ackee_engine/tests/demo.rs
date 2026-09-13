//! The Phase 3 demo in both languages: same scene, same input, same outcome.
//!
//! Builds `samples/demo_rust` (Cargo) and `samples/demo_cpp` (CMake), then simulates
//! each without a GPU. The C++ test is skipped when CMake is unavailable, unless
//! `ACKEE_REQUIRE_CPP=1`.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::game::GameReport;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};

const FRAMES: u64 = 360;

fn assets() -> PathBuf {
    support::root().join("samples/demo_assets")
}

fn rust_module() -> PathBuf {
    support::rust_module("demo_rust")
}

fn cpp_module() -> Option<PathBuf> {
    support::cpp_module("demo_cpp")
}

fn simulate(module: &Path, recording: InputRecording, frames: u64, save_dir: &Path) -> GameReport {
    support::simulate(module, &assets(), recording, frames, save_dir)
}

fn scratch(name: &str) -> PathBuf {
    support::scratch("demo", name)
}

fn assert_played_the_level(report: &GameReport, language: &str) {
    assert_eq!(report.frames, FRAMES, "{language}");
    let score = report.globals.get("score").copied().unwrap_or_default();
    assert_eq!(
        score, 2.0,
        "{language}: collected the two pickups on the path ({report:?})"
    );
    assert!(
        !report.positions.contains_key("PickupPath1")
            && !report.positions.contains_key("PickupPath2")
    );
    assert!(
        report.positions.contains_key("PickupPlatform"),
        "other pickups remain"
    );
    let player = report.positions["Player"];
    assert!(
        player.z < -1.0,
        "{language}: walked forward past the pickups, at {player}"
    );
    assert!(
        (player.y - 0.9).abs() < 0.15,
        "{language}: standing on the floor, at {player}"
    );
    assert!(
        report
            .sounds
            .iter()
            .filter(|s| *s == "sounds/pickup.wav")
            .count()
            == 2,
        "{:?}",
        report.sounds
    );
    assert!(
        report.sounds.iter().any(|s| s == "sounds/jump.wav"),
        "{:?}",
        report.sounds
    );
    let crate3 = report.positions["Crate3"];
    assert!(
        (crate3.y - 1.5).abs() < 0.05,
        "{language}: stacked crate settled in place, at {crate3}"
    );
}

#[test]
fn rust_demo_plays_the_recorded_route() {
    let recording = InputRecording::load(&assets().join("replays/collect.ron")).unwrap();
    let report = simulate(&rust_module(), recording, FRAMES, &scratch("rust"));
    assert_played_the_level(&report, "Rust");
}

#[test]
fn cpp_and_rust_demos_behave_identically() {
    let Some(cpp) = cpp_module() else { return };
    let recording = InputRecording::load(&assets().join("replays/collect.ron")).unwrap();
    let rust_dir = scratch("parity_rust");
    let cpp_dir = scratch("parity_cpp");
    let rust_report = simulate(&rust_module(), recording.clone(), FRAMES, &rust_dir);
    let cpp_report = simulate(&cpp, recording, FRAMES, &cpp_dir);
    std::fs::write(rust_dir.join("report.json"), rust_report.to_json()).unwrap();
    std::fs::write(cpp_dir.join("report.json"), cpp_report.to_json()).unwrap();
    assert_played_the_level(&cpp_report, "C++");

    assert_eq!(
        cpp_report.globals.keys().collect::<Vec<_>>(),
        rust_report.globals.keys().collect::<Vec<_>>()
    );
    for (name, value) in &rust_report.globals {
        assert!(
            (cpp_report.globals[name] - value).abs() < 1e-4,
            "global {name}: C++ {} vs Rust {value}",
            cpp_report.globals[name]
        );
    }
    assert_eq!(
        cpp_report.positions.keys().collect::<Vec<_>>(),
        rust_report.positions.keys().collect::<Vec<_>>()
    );
    for (name, position) in &rust_report.positions {
        let difference = (cpp_report.positions[name] - *position).length();
        assert!(
            difference < 1e-3,
            "{name}: C++ {} vs Rust {position} (difference {difference})",
            cpp_report.positions[name]
        );
    }
    assert_eq!(cpp_report.sounds, rust_report.sounds);
}

#[test]
fn save_and_load_restore_the_level() {
    let key = |frame, key, down| KeyEvent { frame, key, down };
    let recording = InputRecording {
        events: vec![
            key(20, KeyCode::F5, true),
            key(21, KeyCode::F5, false),
            key(25, KeyCode::KeyW, true),
            key(160, KeyCode::KeyW, false),
            key(200, KeyCode::F9, true),
            key(201, KeyCode::F9, false),
        ],
    };
    let dir = scratch("save_load");

    // Before loading: two pickups collected.
    let before = simulate(&rust_module(), recording.clone(), 190, &dir);
    assert_eq!(before.globals["score"], 2.0);
    assert!(dir.join("quicksave.ron").is_file(), "the game was saved");

    // After loading the save from frame 20: score, pickups and player position are back.
    let after = simulate(&rust_module(), recording, 240, &dir);
    assert_eq!(after.globals["score"], 0.0, "{after:?}");
    assert!(
        after.positions.contains_key("PickupPath1") && after.positions.contains_key("PickupPath2")
    );
    let player = after.positions["Player"];
    assert!(
        player.z > 7.0,
        "player restored near the start, at {player}"
    );

    let saved = ackee_engine::scene::format::SceneFile::load(&dir.join("quicksave.ron")).unwrap();
    assert!(
        saved
            .entities
            .iter()
            .any(|e| e.name.as_deref() == Some("Player"))
    );
}
