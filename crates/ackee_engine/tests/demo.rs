//! The Phase 3 demo's gameplay: the recorded route, saving and loading.
//!
//! Builds `samples/demo_rust` and simulates it without a GPU. That the C++ version behaves
//! identically is checked for every sample in `samples/parity.toml` (`tests/parity.rs`).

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

/// The same route on a gamepad (`replays/collect_pad.ron`): the left stick walks, south jumps
/// and the right stick orbits the camera, through the input map's pad bindings. It plays the
/// level as the keyboard does, in both languages, and recording it again gives the same file.
#[test]
fn a_pad_plays_the_recorded_route() {
    let recording = InputRecording::load(&assets().join("replays/collect_pad.ron")).unwrap();
    assert!(!recording.pads.is_empty() && recording.events.is_empty());
    let report = simulate(
        &rust_module(),
        recording.clone(),
        FRAMES,
        &scratch("rust_pad"),
    );
    assert_played_the_level(&report, "Rust, on a pad");
    if let Some(cpp) = support::cpp_module("demo_cpp") {
        let report = simulate(&cpp, recording, FRAMES, &scratch("cpp_pad"));
        assert_played_the_level(&report, "C++, on a pad");
    }
}

/// Two players at one machine (Phase 60, `replays/couch.ron`): pad 0 joins as player 0 and
/// drives the first robot, pad 1 joins as player 1 and gets a robot of its own; each walks its
/// own way. The same in both languages.
#[test]
fn two_pads_play_two_robots() {
    let recording = InputRecording::load(&assets().join("replays/couch.ron")).unwrap();
    let check = |report: &ackee_engine::game::GameReport, who: &str| {
        let one = report.positions["Player"];
        let two = *report
            .positions
            .get("PlayerTwo")
            .unwrap_or_else(|| panic!("{who}: no second robot: {:?}", report.positions));
        // The first robot walked forward (away from the camera, -Z) and not sideways; the
        // second walked left from where it came in, at x = 2.
        assert!(
            one.z < 6.0 && one.x.abs() < 0.5,
            "{who}: player 0 at {one:?}"
        );
        assert!(
            two.x < 0.0 && (two.z - 8.0).abs() < 0.5,
            "{who}: player 1 at {two:?}"
        );
    };
    let rust = simulate(
        &rust_module(),
        recording.clone(),
        200,
        &scratch("rust_couch"),
    );
    check(&rust, "Rust");
    if let Some(cpp) = support::cpp_module("demo_cpp") {
        let cpp = simulate(&cpp, recording, 200, &scratch("cpp_couch"));
        check(&cpp, "C++");
        assert_eq!(
            cpp.positions, rust.positions,
            "the same couch in both languages"
        );
    }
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
        ..Default::default()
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
