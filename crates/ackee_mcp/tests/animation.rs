//! `animation.clips`, `animation.chain_map` and `animation.debug` (Phase 80): a character's
//! clips with their windows and curves, a chain map proposed between two skeletons, and the
//! animation debugger on the game being played.

mod support;

use std::path::Path;

use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes};
use ackee_engine::asset::export_glb;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::core::math::Quat;
use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions};
use ackee_mcp::testing::Harness;
use serde_json::json;
use support::{failed, ok};

const GRAPH: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "Swing"}),
                (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
    ],
)
"#;

const CHARACTER: &str = r#"(
    model: "models/hero.glb",
    animation_graph: Some("hero.animgraph.ron"),
    notify_states: {"Swing": [(name: "Hit", begin: 0.2, end: 0.45)]},
    events: {"Swing": [(time: 0.3, name: "Whoosh")]},
    curves: {"Swing": [(name: "Glow", keys: [(time: 0.0, value: 0.0), (time: 1.0, value: 1.0)])]},
)"#;

/// The demo's project with a swinging hero in its level and a second copy of the figure.
fn harness(name: &str) -> (std::path::PathBuf, Harness) {
    let dir = support::project(name);
    let assets = dir.join("assets");
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().unwrap();
    model.animations.push(AnimationClip {
        name: "Swing".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: skeleton.joint_index("rightUpperArm").unwrap(),
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![Quat::IDENTITY, Quat::from_rotation_x(1.2)]),
            step: false,
        }],
        morph_channels: Vec::new(),
    });
    std::fs::create_dir_all(assets.join("models")).unwrap();
    let glb = export_glb(&model);
    std::fs::write(assets.join("models/hero.glb"), &glb).unwrap();
    std::fs::write(assets.join("models/twin.glb"), &glb).unwrap();
    std::fs::write(assets.join("hero.animgraph.ron"), GRAPH).unwrap();
    std::fs::write(assets.join("hero.character.ron"), CHARACTER).unwrap();
    let level = std::fs::read_to_string(assets.join("level.ron")).unwrap();
    let level = level.replacen(
        "entities: [",
        "entities: [\n        (name: Some(\"Hero\"), character: Some((asset: \"hero.character.ron\"))),",
        1,
    );
    std::fs::write(assets.join("level.ron"), level).unwrap();
    let session = Session::open(SessionOptions {
        project: dir.clone(),
        ..SessionOptions::default()
    })
    .unwrap_or_else(|error| panic!("{error}"))
    .shared();
    let mut harness = Harness::sets(
        |server| ackee_mcp::tools::add_all(server, session.clone(), Some(support::logs())),
        Permission::ALL.to_vec(),
    );
    harness.initialize();
    (dir, harness)
}

#[test]
fn a_characters_clips_carry_their_windows_events_and_curves() {
    let (_dir, mut harness) = harness("animation_clips");
    let result = harness.call(
        "animation.clips",
        json!({ "path": "hero.character.ron", "clip": "Swing" }),
    );
    let clips = ok(&result)["clips"].as_array().unwrap().clone();
    assert_eq!(clips.len(), 1, "{result}");
    let swing = &clips[0];
    assert_eq!(swing["duration"], 1.0);
    assert_eq!(swing["windows"][0]["name"], "Hit");
    assert_eq!(swing["windows"][0]["end"], 0.45);
    assert_eq!(swing["events"][0]["name"], "Whoosh");
    assert_eq!(swing["curves"][0]["name"], "Glow");
    let message = failed(&harness.call(
        "animation.clips",
        json!({ "path": "hero.character.ron", "clip": "Nope" }),
    ));
    assert!(message.contains("Nope"), "{message}");
}

#[test]
fn a_chain_map_is_proposed_between_two_skeletons() {
    let (_dir, mut harness) = harness("animation_chain_map");
    let result = harness.call(
        "animation.chain_map",
        json!({ "source": "models/hero.glb", "target": "models/twin.glb" }),
    );
    let out = ok(&result);
    assert_eq!(out["source_root"], out["target_root"]);
    let chains = out["chains"].as_array().unwrap();
    assert!(
        chains.len() >= 4,
        "legs, arms and the spine at least: {result}"
    );
    assert!(chains.iter().any(|c| c["ik"] == true), "legs get goals");
    assert_eq!(out["problems"].as_array().unwrap().len(), 0);
    let map = out["map"].as_str().unwrap();
    assert!(ackee_engine::anim::ChainMap::parse(map, Path::new("x")).is_ok());
}

#[test]
fn the_debugger_shows_a_playing_characters_clip_and_notifies_and_scrubs_back() {
    let (_dir, mut harness) = harness("animation_debug");
    let message = failed(&harness.call("animation.debug", json!({})));
    assert!(message.contains("nothing is playing"), "{message}");
    let played = harness.call("editor.play", json!({}));
    assert_eq!(ok(&played)["state"], "playing", "{played}");
    harness.call("editor.pause", json!({}));
    // The first call starts the recording; the steps after it are what it holds.
    harness.call("animation.debug", json!({}));
    let stepped = harness.call("editor.step", json!({ "frames": 40 }));
    ok(&stepped);
    let result = harness.call("animation.debug", json!({ "name": "Hero" }));
    let out = ok(&result);
    let hero = &out["characters"][0];
    assert_eq!(hero["name"], "Hero", "{result}");
    assert_eq!(hero["clips"][0]["clip"], "Swing");
    assert_eq!(hero["clips"][0]["weight"], 1.0);
    let timeline = out["timeline"].as_array().unwrap().clone();
    let (first, last) = (timeline[0].as_u64().unwrap(), timeline[1].as_u64().unwrap());
    assert!(last > first, "{result}");
    // Somewhere in those ticks the hit window was open.
    let mut heard = false;
    for tick in first..=last {
        let back = harness.call("animation.debug", json!({ "tick": tick, "name": "Hero" }));
        let events = ok(&back)["characters"][0]["events"].clone();
        heard |= events
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e == "Swing/Hit:tick"));
    }
    assert!(heard, "the window's ticks are on the timeline");
}
