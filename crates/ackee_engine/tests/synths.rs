//! Phase 64: synths in real headless runs.
//!
//! The buggy sample's engine is a synth graph driven from gameplay: its revs and throttle set
//! every tick, a backfire fired on each gear change. Driven by the recorded drive twice, the run
//! reports the same synth hash; and the hash moves when the drive does, so it is the drive that
//! is heard, not a constant.

mod support;

use std::collections::BTreeMap;

use ackee_engine::platform::InputRecording;

fn drive(frames: u64) -> String {
    let module = support::rust_module("buggy_rust");
    let assets = support::root().join("samples/terrain_assets");
    let dir = support::scratch("synths", "drive");
    support::simulate_scene(
        Some(&module),
        &[],
        &assets.join("buggy.ron"),
        Some(&assets.join("buggy_input.ron")),
        InputRecording::load(&assets.join("replays/drive.ron")).unwrap(),
        frames,
        &dir,
    )
    .to_json()
}

fn synths(report: &str) -> BTreeMap<String, String> {
    let start = report
        .find("\"synths\"")
        .unwrap_or_else(|| panic!("the report has synths:\n{report}"));
    report[start..]
        .lines()
        .skip(1)
        .take_while(|l| !l.trim_start().starts_with('}'))
        .filter_map(|l| {
            let (k, v) = l.trim().trim_end_matches(',').split_once(": ")?;
            Some((k.trim_matches('"').to_owned(), v.to_owned()))
        })
        .collect()
}

#[test]
fn the_buggys_engine_synth_replays_to_the_same_samples() {
    let first = drive(300);
    let second = drive(300);
    let heard = synths(&first);
    assert_eq!(heard.len(), 1, "one engine is heard: {heard:?}");
    assert!(
        heard.keys().all(|k| k.ends_with("engine.synth.ron")),
        "{heard:?}"
    );
    assert_eq!(heard, synths(&second), "the drive is heard the same twice");
    let longer = synths(&drive(360));
    assert_ne!(heard, longer, "more drive is more engine");
}
