//! ABI 1.61's sample (`samples/canal_rust`) through the engine's whole schedule, without a GPU:
//! the sea stays out of the dock while it is dry, the water let in rises to the sea's level and
//! floats the crates, and draining it sets them down again.

mod support;

use ackee_engine::game::GameReport;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};

fn run(name: &str, events: Vec<KeyEvent>, frames: u64) -> GameReport {
    support::simulate_scene(
        Some(&support::rust_module("canal_rust")),
        &[],
        &support::root().join("samples/terrain_assets/canal.ron"),
        None,
        InputRecording {
            events,
            ..Default::default()
        },
        frames,
        &support::scratch("canal", name),
    )
}

/// F, pressed on a frame.
fn press_f(frame: u64) -> Vec<KeyEvent> {
    [(frame, true), (frame + 2, false)]
        .map(|(frame, down)| KeyEvent {
            frame,
            key: KeyCode::KeyF,
            down,
        })
        .to_vec()
}

#[test]
fn the_dock_is_dry_until_the_sea_is_let_in() {
    let report = run("dry", Vec::new(), 30);
    assert_eq!(report.globals["dock_depth"], 0.0, "{report:?}");
    assert_eq!(report.globals["water_area"], 0.0);
}

#[test]
fn the_dock_fills_to_the_seas_level_and_floats_what_stands_in_it() {
    let report = run("full", Vec::new(), 620);
    let global = |name: &str| report.globals[name];
    assert!((global("dock_depth") - 7.0).abs() < 0.3, "{report:?}");
    assert_eq!(global("dock_is_ours"), 1.0);
    assert!(global("water_area") > 1500.0, "{}", global("water_area"));
    assert_eq!(global("splashes"), 3.0);
    assert_eq!(global("afloat"), 3.0);
}

#[test]
fn draining_the_dock_leaves_it_dry() {
    let report = run("drained", press_f(560), 1100);
    assert_eq!(report.globals["dock_depth"], 0.0, "{report:?}");
    assert_eq!(report.globals["afloat"], 0.0);
}
