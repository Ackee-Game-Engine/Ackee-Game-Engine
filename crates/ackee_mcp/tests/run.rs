//! The `game.*`, `test.*`, `profile.*`, `build.*` and `logs.*` tools.
//!
//! The ones that start a child process need the `ackee` tool beside the server, which only
//! the `ackee mcp` binary has; `crates/ackee_cli/tests/cli.rs` runs those for real. What is
//! here is everything the server answers on its own, and that the rest fail clearly without
//! the tool rather than hanging or lying.

mod support;

use serde_json::json;
use support::{failed, harness, ok, text};

#[test]
fn the_log_is_read_filtered_and_cleared() {
    let (_dir, _session, mut harness) = harness("logs");
    let logs = support::logs();
    logs.clear();
    logs.push("2026-09-16T00:00:00Z  INFO ackee: opened the scene");
    logs.push("2026-09-16T00:00:01Z  WARN ackee: a texture is missing");
    logs.push("2026-09-16T00:00:02Z  INFO ackee: saved the scene");

    let result = harness.call("logs.read", json!({}));
    let read = ok(&result);
    assert_eq!(read["returned"], 3);
    assert_eq!(read["buffered"], 3);
    assert!(
        read["lines"][0]
            .as_str()
            .expect("a line")
            .contains("opened the scene")
    );

    let result = harness.call("logs.read", json!({ "contains": "missing" }));
    assert_eq!(ok(&result)["returned"], 1);

    // The last few lines, which is what a client usually wants.
    let result = harness.call("logs.read", json!({ "limit": 1 }));
    let last = ok(&result);
    assert_eq!(last["returned"], 1);
    assert!(
        last["lines"][0]
            .as_str()
            .expect("a line")
            .contains("saved the scene")
    );

    let result = harness.call("logs.clear", json!({}));
    assert_eq!(ok(&result)["dropped"], 3);
    let result = harness.call("logs.read", json!({}));
    assert_eq!(ok(&result)["returned"], 0);
}

#[test]
fn the_log_is_a_resource() {
    let (_dir, _session, mut harness) = harness("logs_resource");
    let logs = support::logs();
    logs.clear();
    logs.push("2026-09-16T00:00:00Z  INFO ackee: hello");
    let read = harness.result("resources/read", json!({ "uri": "ackee://logs" }));
    assert_eq!(read["contents"][0]["mimeType"], "text/plain");
    assert!(
        read["contents"][0]["text"]
            .as_str()
            .expect("text")
            .contains("hello")
    );
}

#[test]
fn a_replay_is_written_from_key_events() {
    let (dir, _session, mut harness) = harness("recording");
    let result = harness.call(
        "input.write_recording",
        json!({
            "path": "replays/walk.ron",
            "events": [
                { "frame": 20, "key": "KeyW", "down": false },
                { "frame": 1, "key": "KeyW", "down": true },
                { "frame": 10, "key": "Space", "down": true },
                { "frame": 11, "key": "Space", "down": false },
            ],
        }),
    );
    let written = ok(&result);
    assert_eq!(written["path"], "replays/walk.ron");
    assert_eq!(written["events"], 4);

    // It loads, and the events come back in frame order whatever order they were given in.
    let recording =
        ackee_engine::platform::InputRecording::load(&dir.join("assets/replays/walk.ron"))
            .expect("the recording loads");
    let frames: Vec<u64> = recording.events.iter().map(|event| event.frame).collect();
    assert_eq!(frames, [1, 10, 11, 20]);

    let message = failed(&harness.call(
        "input.write_recording",
        json!({ "path": "replays/bad.ron", "events": [{ "frame": 1, "key": "Wiggle", "down": true }] }),
    ));
    assert!(message.contains("not a key"), "{message}");

    let message = failed(&harness.call(
        "input.write_recording",
        json!({ "path": "../escape.ron", "events": [] }),
    ));
    assert!(message.contains("stay inside it"), "{message}");
}

#[test]
fn a_headless_session_says_it_has_no_renderer() {
    let (_dir, _session, mut harness) = harness("render_stats");
    let message = failed(&harness.call("render.stats", json!({})));
    assert!(message.contains("no renderer"), "{message}");
    assert!(message.contains("game.screenshot"), "{message}");
}

/// `render.pipeline` and `render.debug_view` (ADR 0069): refused without a renderer, and with
/// one, each reads what is in force and sets what it names, by name.
#[test]
fn the_pipeline_and_the_debug_views_are_read_and_set_by_name() {
    use ackee_engine::render::Renderer;
    let (_dir, session, mut harness) = harness("render_pipeline");
    for tool in ["render.pipeline", "render.debug_view"] {
        let message = failed(&harness.call(tool, json!({})));
        assert!(message.contains("no renderer"), "{tool}: {message}");
    }
    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(error) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: {error}");
            return;
        }
        Err(error) => panic!("no renderer: {error}"),
    };
    let full = renderer.deferred_available();
    ackee_engine::render::insert_renderer(session.borrow_mut().editor_mut().world_mut(), renderer);

    let read = harness.call("render.pipeline", json!({}));
    let read = ok(&read);
    assert_eq!(read["setting"], serde_json::Value::Null);
    assert_eq!(read["deferredAvailable"], full);
    let set = harness.call("render.pipeline", json!({ "pipeline": "deferred" }));
    assert_eq!(ok(&set)["setting"], "deferred");
    {
        let mut session = session.borrow_mut();
        let world = session.editor_mut().world_mut();
        world
            .resource_scope::<Renderer, _>(|world, renderer| renderer.render_world(world))
            .expect("a frame draws");
    }
    let stats = harness.call("render.stats", json!({}));
    let stats = ok(&stats);
    assert!(stats["deferred"]["asked"].as_bool().expect("a switch"));
    let pipeline = stats["pipeline"].as_str().expect("named").to_owned();
    assert!(
        pipeline == "forward" || pipeline == "deferred",
        "{pipeline}"
    );
    let after = harness.call("render.pipeline", json!({}));
    assert_eq!(ok(&after)["active"], pipeline.as_str());
    if !full {
        assert_eq!(pipeline, "forward", "deferred drew below the Full tier");
    }
    let back = harness.call("render.pipeline", json!({ "pipeline": "default" }));
    assert_eq!(ok(&back)["setting"], serde_json::Value::Null);
    // A pipeline the engine does not have is refused, not taken for forward.
    let answer = harness.request(
        "tools/call",
        json!({ "name": "render.pipeline", "arguments": { "pipeline": "visibility" } }),
    );
    assert!(
        answer["error"].is_object() || answer["result"]["isError"] == true,
        "{answer}"
    );

    let views = harness.call("render.debug_view", json!({}));
    let views = ok(&views);
    assert_eq!(views["debugView"], "Lit");
    assert_eq!(views["gbufferView"], "none");
    assert!(
        views["gbufferViews"]
            .as_array()
            .expect("names")
            .iter()
            .any(|name| name == "gbuffer_base_color")
    );
    let set = harness.call("render.debug_view", json!({ "view": "gbuffer_roughness" }));
    assert_eq!(ok(&set)["gbufferView"], "gbuffer_roughness");
    assert_eq!(ok(&set)["debugView"], "Lit");
    let set = harness.call("render.debug_view", json!({ "view": "Normals" }));
    assert_eq!(ok(&set)["debugView"], "Normals");
    assert_eq!(ok(&set)["gbufferView"], "none");
    let set = harness.call("render.debug_view", json!({ "view": "none" }));
    assert_eq!(ok(&set)["debugView"], "Lit");
    let message = failed(&harness.call("render.debug_view", json!({ "view": "bogus" })));
    assert!(message.contains("bogus"), "{message}");
}

#[test]
fn a_run_that_cannot_happen_comes_back_as_a_failed_tool() {
    let (_dir, _session, mut harness) = harness("run_missing");
    // The scratch project has no module to build, so every tool that shells out fails. What
    // matters is that each says why, as a failed tool rather than a protocol error, and that
    // none of them hangs. `crates/ackee_cli/tests/cli.rs` runs them against a real project.
    for (tool, arguments) in [
        ("game.run", json!({ "frames": 1 })),
        ("game.screenshot", json!({ "frames": 1 })),
        ("profile.capture", json!({ "frames": 1 })),
        ("build.bake", json!({})),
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

/// Cooking needs no gameplay module, so it is the one that runs through here.
#[test]
fn the_assets_are_cooked() {
    let (dir, _session, mut harness) = harness("cook");
    let result = harness.call("build.cook", json!({}));
    let cooked = ok(&result);
    assert_eq!(cooked["ok"], true, "{cooked}");
    assert!(
        cooked["output"]
            .as_array()
            .expect("output")
            .iter()
            .any(|line| line.as_str().is_some_and(|line| line.contains("cooked"))),
        "{cooked}"
    );
    assert!(dir.join("dist/assistant_demo.ackpak").exists());
}

#[test]
fn every_run_argument_is_read_by_its_handler() {
    let (_dir, _session, mut harness) = harness("run_arguments");
    harness.call(
        "game.run",
        json!({ "frames": 1, "replay": "replays/collect.ron", "record": "replays/out.ron", "output": true }),
    );
    harness.call(
        "game.screenshot",
        json!({
            "frames": 1,
            "replay": "replays/collect.ron",
            "size": [320, 180],
            "path": "textures/shot.png",
        }),
    );
    harness.call(
        "profile.capture",
        json!({ "frames": 1, "replay": "replays/collect.ron", "top": 5 }),
    );
    harness.call(
        "input.write_recording",
        json!({ "path": "replays/x.ron", "events": [] }),
    );
    harness.call("test.parity", json!({ "samples": ".", "names": ["demo"] }));
    harness.call(
        "test.cargo",
        json!({ "package": "assistant_demo", "filter": "nothing", "output": true }),
    );
    harness.call("test.game", json!({ "filter": "nothing", "output": true }));
    harness.call("build.cook", json!({ "out": "dist/game.ackpak" }));
    harness.call("build.package", json!({ "out": "dist", "mode": "static" }));
    harness.call("build.bake", json!({ "scene": "level.ron" }));
    harness.call("logs.read", json!({ "limit": 5, "contains": "x" }));
    harness.call("logs.clear", json!({}));
    harness.call("render.stats", json!({}));
    harness.call("render.pipeline", json!({ "pipeline": "default" }));
    harness.call("render.debug_view", json!({ "view": "none" }));
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_run_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::run::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
