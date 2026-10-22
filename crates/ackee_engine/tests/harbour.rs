//! Phase 52j: the harbour sample in a real headless run.
//!
//! The sailor's recorded swim replays to the same report twice; on the way the storm comes in
//! and raises the sea (its waves follow the weather), the sailor swims, and the dinghy is
//! pushed out from where it lay.

mod support;

use ackee_engine::platform::InputRecording;

#[test]
fn the_harbour_swim_replays_and_the_storm_raises_the_sea() {
    let module = support::rust_module("harbour_rust");
    let assets = support::root().join("samples/harbour_assets");
    let swim = || {
        let dir = support::scratch("harbour", "swim");
        let report = support::simulate_scene(
            Some(&module),
            &[],
            &assets.join("level.ron"),
            Some(&assets.join("input.ron")),
            InputRecording::load(&assets.join("replays/swim.ron")).unwrap(),
            480,
            &dir,
        );
        report.to_json()
    };
    let first = swim();
    let second = swim();
    assert_eq!(first, second, "the swim replays identically");
    let report: std::collections::BTreeMap<String, f64> = first
        .lines()
        .filter_map(|l| {
            let (k, v) = l.trim().trim_end_matches(',').split_once(": ")?;
            Some((k.trim_matches('"').to_owned(), v.parse().ok()?))
        })
        .collect();
    assert_eq!(report["storm"], 1.0, "the storm was called: {first}");
    assert!(report["peak"] > 0.6, "the storm raised the sea: {first}");
    assert!(report["strokes"] > 30.0, "the sailor swam: {first}");
    assert!(
        report["dinghy_z"] < 39.5,
        "the dinghy was pushed out: {first}"
    );
}
