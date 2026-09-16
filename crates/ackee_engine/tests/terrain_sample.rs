//! The island sample: the walker crosses the beach onto the grass with a footstep for each
//! ground it stands on, the terrain under it is always loaded however far it walks, the
//! boulders roll down the hill, and both languages play it out the same way.
//!
//! Builds `samples/terrain_rust` and `samples/terrain_cpp` and simulates each without a GPU.

mod support;

use std::path::PathBuf;

use ackee_engine::game::GameReport;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};

fn assets() -> PathBuf {
    support::root().join("samples/terrain_assets")
}

fn replay() -> InputRecording {
    InputRecording::load(&assets().join("replays/walk.ron")).unwrap()
}

/// Walking north (inland) from the first frame to the last.
fn walk_north(frames: u64) -> InputRecording {
    InputRecording {
        events: vec![
            KeyEvent {
                frame: 2,
                key: KeyCode::KeyW,
                down: true,
            },
            KeyEvent {
                frame: frames - 2,
                key: KeyCode::KeyW,
                down: false,
            },
        ],
    }
}

fn count(report: &GameReport, sound: &str) -> usize {
    report.sounds.iter().filter(|s| *s == sound).count()
}

fn steps(report: &GameReport) -> usize {
    ["step_sand", "step_grass", "step_rock"]
        .iter()
        .map(|name| count(report, &format!("sounds/{name}.wav")))
        .sum()
}

#[test]
fn the_walker_crosses_the_beach_onto_the_grass() {
    let dir = support::scratch("terrain_sample", "rust_walk");
    let report = support::simulate(
        &support::rust_module("terrain_rust"),
        &assets(),
        replay(),
        480,
        &dir,
    );

    // The footsteps follow the ground: sand where the walker starts, grass once it is up the
    // beach, and none of the rock that is half a kilometer inland.
    assert!(count(&report, "sounds/step_sand.wav") >= 2, "{report:?}");
    assert!(count(&report, "sounds/step_grass.wav") >= 8, "{report:?}");
    assert_eq!(count(&report, "sounds/step_rock.wav"), 0, "{report:?}");
    assert_eq!(report.globals["steps"], steps(&report) as f64);

    // The replay turns the camera halfway through, and the walker walks where the camera looks,
    // so it leaves the beach on a curve. Wherever that takes it, it is off the sand it started
    // on, above the water, and standing on ground it walked to.
    let walker = report.positions["Walker"];
    let walked = ((walker.x - 0.0).powi(2) + (walker.z - 878.0).powi(2)).sqrt();
    assert!(walked > 20.0, "walked at least 20 m: {walker:?}");
    assert!(
        walker.y > 13.0 && walker.y < 40.0,
        "above the water, on the low ground: {walker:?}"
    );
}

/// The done-when walk: the ground under the character is always there, however far it walks,
/// and the surfaces it crosses name themselves.
#[test]
fn a_long_walk_inland_never_runs_out_of_ground() {
    const FRAMES: u64 = 7500;
    let dir = support::scratch("terrain_sample", "rust_inland");
    let report = support::simulate(
        &support::rust_module("terrain_rust"),
        &assets(),
        walk_north(FRAMES),
        FRAMES,
        &dir,
    );

    // Walking a hundred seconds at 6 m/s crosses the beach, the meadows and the rock cap in
    // the middle of the island — about 600 m and four tiles.
    let walker = report.positions["Walker"];
    eprintln!(
        "the walker ended at {walker:?} after {} steps: {} on sand, {} on grass, {} on rock",
        steps(&report),
        count(&report, "sounds/step_sand.wav"),
        count(&report, "sounds/step_grass.wav"),
        count(&report, "sounds/step_rock.wav"),
    );
    assert!(walker.z < 260.0, "reached the middle: {walker:?}");
    assert!(walker.y > 100.0, "climbed the cap: {walker:?}");
    for ground in ["step_sand", "step_grass", "step_rock"] {
        assert!(
            count(&report, &format!("sounds/{ground}.wav")) > 0,
            "{ground} underfoot at some point"
        );
    }
    // A step every 2.1 m: had the ground ever gone missing under it, the walker would have
    // fallen through and stopped stepping.
    assert!(steps(&report) > 200, "{} steps", steps(&report));
}

#[test]
fn boulders_roll_down_the_hill() {
    let dir = support::scratch("terrain_sample", "rust_boulders");
    let report = support::simulate(
        &support::rust_module("terrain_rust"),
        &assets(),
        replay(),
        480,
        &dir,
    );
    for name in ["Boulder1", "Boulder4", "Boulder6"] {
        let boulder = report.positions[name];
        assert!(
            boulder.z > 806.0,
            "{name} rolled down the slope, toward the beach: {boulder:?}"
        );
        assert!(
            boulder.y > 12.0,
            "{name} is still above the sea: {boulder:?}"
        );
    }
}

/// The recorded replay is compared through `samples/parity.toml` (`tests/parity.rs`); this
/// adds the long walk inland, which crosses tiles as they stream.
#[test]
fn cpp_and_rust_walk_the_island_identically() {
    let Some(cpp) = support::cpp_module("terrain_cpp") else {
        return;
    };
    let rust = support::rust_module("terrain_rust");
    let recording = walk_north(1800);
    let rust_dir = support::scratch("terrain_sample", "parity_rust");
    let cpp_dir = support::scratch("terrain_sample", "parity_cpp");
    let rust_report = support::simulate(&rust, &assets(), recording.clone(), 1800, &rust_dir);
    let cpp_report = support::simulate(&cpp, &assets(), recording, 1800, &cpp_dir);
    std::fs::write(rust_dir.join("report.json"), rust_report.to_json()).unwrap();
    std::fs::write(cpp_dir.join("report.json"), cpp_report.to_json()).unwrap();
    assert_eq!(
        cpp_report.to_json(),
        rust_report.to_json(),
        "identical outcomes"
    );
}
