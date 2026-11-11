//! `cinematics.sequence`, `cinematics.edit`, `cinematics.render` and
//! `cinematics.record_take` (Phase 81): a sequence read as its timeline, changed a step at a
//! time, rendered, and gameplay recorded into one.

mod support;

use ackee_mcp::desc::Permission;
use ackee_mcp::session::{Session, SessionOptions};
use ackee_mcp::testing::Harness;
use serde_json::json;
use support::{failed, ok, text};

fn harness(name: &str) -> (std::path::PathBuf, Harness) {
    let dir = support::project(name);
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
fn a_sequence_reads_as_its_timeline() {
    let (_dir, mut harness) = harness("cinematics_sequence");
    let result = harness.call(
        "cinematics.sequence",
        json!({ "path": "cutscenes/opening.sequence.ron", "time": 0.5 }),
    );
    let out = ok(&result);
    assert_eq!(out["duration"], 2.0, "{out}");
    assert_eq!(out["properties"][0]["field"], "intensity");
    assert_eq!(out["properties"][0]["keys"], 3);
    assert_eq!(out["at"]["fade"], 0.0);
    assert!(out["at"].get("shot").is_none(), "no shot: {out}");
    let message = failed(&harness.call(
        "cinematics.sequence",
        json!({ "path": "cutscenes/missing.sequence.ron" }),
    ));
    assert!(message.contains("missing"), "{message}");
}

#[test]
fn a_timeline_is_changed_a_step_at_a_time() {
    let (dir, mut harness) = harness("cinematics_edit");
    let path = "cutscenes/opening.sequence.ron";
    let call = |harness: &mut Harness, arguments: serde_json::Value| {
        let mut arguments = arguments;
        arguments["path"] = json!(path);
        harness.call("cinematics.edit", arguments)
    };
    let result = call(
        &mut harness,
        json!({ "action": "add", "kind": "shot", "name": "Sunrise", "time": 0.0,
                "seconds": 1.5, "camera": "Camera" }),
    );
    assert_eq!(ok(&result)["moment"], json!({ "kind": "shot", "index": 0 }));
    for (time, text) in [(1.2, "Clouds."), (0.4, "Morning.")] {
        let result = call(
            &mut harness,
            json!({ "action": "add", "kind": "caption", "time": time, "seconds": 1.0,
                    "text": text, "speaker": "Narrator" }),
        );
        ok(&result);
    }
    let result = call(
        &mut harness,
        json!({ "action": "add", "kind": "fade", "time": 1.5, "seconds": 0.5, "to": 1.0 }),
    );
    let sequence = &ok(&result)["sequence"];
    // Captions in time order, the shot and the fade on the timeline.
    assert_eq!(sequence["captions"][0]["text"], "Morning.");
    assert_eq!(sequence["captions"][1]["text"], "Clouds.");
    assert_eq!(sequence["shots"][0]["end"], 1.5);
    assert_eq!(sequence["fades"][0]["to"], 1.0);
    // The first caption dragged past the second.
    let result = call(
        &mut harness,
        json!({ "action": "move", "kind": "caption", "index": 0, "time": 1.8 }),
    );
    let out = ok(&result);
    assert_eq!(out["moment"], json!({ "kind": "caption", "index": 1 }));
    assert_eq!(out["sequence"]["captions"][1]["text"], "Morning.");
    // Read back at a time, the shot and the fade say where the timeline is.
    let result = harness.call("cinematics.sequence", json!({ "path": path, "time": 1.75 }));
    let at = &ok(&result)["at"];
    assert_eq!(at["fade"], 0.5, "{at}");
    assert!(at.get("shot").is_none(), "the shot ended at 1.5: {at}");
    let result = call(
        &mut harness,
        json!({ "action": "remove", "kind": "fade", "index": 0 }),
    );
    assert_eq!(ok(&result)["sequence"]["fades"], json!([]));
    // The file holds it all.
    let file =
        ackee_engine::scene::format::SequenceDesc::load(&dir.join("assets").join(path)).unwrap();
    assert_eq!(file.captions.len(), 2);
    assert_eq!(file.shots[0].camera, "Camera");

    // What cannot be done says why.
    for (arguments, says) in [
        (
            json!({ "action": "add", "kind": "shot", "name": "No camera" }),
            "camera",
        ),
        (
            json!({ "action": "remove", "kind": "caption", "index": 9 }),
            "no caption 9",
        ),
        (
            json!({ "action": "add", "kind": "curve_key", "index": 0, "value": 1.0 }),
            "no curve track 0",
        ),
        (
            json!({ "action": "move", "kind": "shot", "index": 0 }),
            "time",
        ),
    ] {
        let message = failed(&call(&mut harness, arguments.clone()));
        assert!(message.contains(says), "{arguments}: {message}");
    }
}

#[test]
fn a_render_or_a_take_that_cannot_happen_says_why() {
    let (_dir, mut harness) = harness("cinematics_run");
    let message = failed(&harness.call(
        "cinematics.render",
        json!({ "sequence": "cutscenes/opening.sequence.ron", "out": "frames",
                "passes": "albedo" }),
    ));
    assert!(message.contains("albedo"), "{message}");
    let message =
        failed(&harness.call("cinematics.record_take", json!({ "out": "takes/run.ron" })));
    assert!(message.contains(".sequence.ron"), "{message}");
    // The scratch project has no module to build, so the runs themselves fail; each as a
    // failed run that says so, not a protocol error and not a hang. `crates/ackee_cli/tests`
    // renders a real sequence.
    for (tool, arguments) in [
        (
            "cinematics.render",
            json!({ "sequence": "cutscenes/opening.sequence.ron", "out": "frames",
                    "frames": 1, "samples": 1, "size": "32x32", "fps": 24.0, "exr": "half",
                    "passes": "all", "burn_in": true }),
        ),
        (
            "cinematics.record_take",
            json!({ "out": "takes/run.sequence.ron", "frames": 2,
                    "replay": "replays/collect.ron", "targets": ["Player"] }),
        ),
    ] {
        let answer = harness.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
        );
        assert!(answer.get("error").is_none(), "{tool}: {answer}");
        let result = &answer["result"];
        if result["isError"] == true {
            assert!(!text(result).is_empty(), "{tool} says why it failed");
        } else {
            assert_eq!(
                result["structuredContent"]["ok"], false,
                "{tool} reports the failure: {result}"
            );
        }
    }
}
