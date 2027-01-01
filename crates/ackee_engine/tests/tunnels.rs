//! ABI 1.60's sample (`samples/tunnels_rust`) through the engine's whole schedule, without a
//! GPU: the road through the hill is open, the tunnel's floor and crown are solid, the hill
//! over it still stands, and removing the tunnel closes the hill again.

mod support;

use ackee_engine::game::GameReport;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};

fn run(name: &str, events: Vec<KeyEvent>, frames: u64) -> GameReport {
    support::simulate_scene(
        Some(&support::rust_module("tunnels_rust")),
        &[],
        &support::root().join("samples/terrain_assets/tunnels.ron"),
        None,
        InputRecording {
            events,
            ..Default::default()
        },
        frames,
        &support::scratch("tunnels", name),
    )
}

/// R, pressed on a frame.
fn press_r(frame: u64) -> [KeyEvent; 2] {
    [(frame, true), (frame + 2, false)].map(|(frame, down)| KeyEvent {
        frame,
        key: KeyCode::KeyR,
        down,
    })
}

#[test]
fn a_road_through_the_hill_is_open_and_solid_all_round() {
    let report = run("through", Vec::new(), 60);
    let global = |name: &str| report.globals[name];
    assert_eq!(global("road_clear"), 1.0, "{report:?}");
    assert!(global("floor").abs() < 0.05, "{}", global("floor"));
    assert!((global("headroom") - 7.5).abs() < 0.05);
    assert!(global("hill_over") > 20.0, "{}", global("hill_over"));
    let metres = global("tunnel_metres");
    assert!((150.0..290.0).contains(&metres), "{metres}");
}

#[test]
fn removing_the_tunnel_closes_the_hill_and_building_it_again_opens_it() {
    let gone = run("gone", press_r(40).to_vec(), 70);
    assert_eq!(gone.globals["tunnel_metres"], 0.0);
    assert_eq!(gone.globals["road_clear"], 0.0, "the hillside is back");
    let events = [press_r(40), press_r(60)].concat();
    let again = run("again", events, 90);
    assert_eq!(again.globals["road_clear"], 1.0);
    assert!(again.globals["tunnel_metres"] > 150.0);
}
