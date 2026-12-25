//! Whole sessions against a real project: the demo's assets with an `ackee.toml` of their
//! own, driven through the tools a client would call.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok, project, text};

// ----- project.* ---------------------------------------------------------------------------

#[test]
fn project_info_describes_the_open_project() {
    let (dir, _session, mut harness) = harness("info");
    let result = harness.call("project.info", json!({}));
    let info = ok(&result);
    assert_eq!(info["name"], "assistant_demo");
    assert_eq!(info["language"], "Rust");
    assert_eq!(info["scene"]["startup"], "assets/level.ron");
    assert_eq!(info["scene"]["open"], "level.ron");
    assert_eq!(info["scene"]["dirty"], false);
    assert_eq!(info["input"], "assets/input.ron");
    let asset_root = ackee_project::normalize(&dir.join("assets")).unwrap();
    assert_eq!(
        info["assetRoot"].as_str().map(str::to_lowercase),
        Some(asset_root.to_string_lossy().to_lowercase())
    );
    // The asset root is inside the project, so there is one sandbox root.
    assert_eq!(info["roots"].as_array().expect("roots").len(), 1);
    assert_eq!(info["window"]["width"], 1280);
    assert_eq!(info["net"]["tickRate"], 60);
    assert!(info["graphModules"].as_array().expect("graphs").is_empty());
}

#[test]
fn settings_are_written_back_with_the_files_comments_kept() {
    let (dir, _session, mut harness) = harness("settings");
    let result = harness.call(
        "project.set_settings",
        json!({
            "window": { "title": "Assistant demo", "width": 800, "height": 600, "vsync": false },
            "physics_layers": {
                "names": ["player", "pickup"],
                "ignore": [["player", "pickup"]],
            },
        }),
    );
    let info = ok(&result);
    assert_eq!(info["window"]["title"], "Assistant demo");
    assert_eq!(info["window"]["width"], 800);
    assert_eq!(
        info["physics"]["layers"]["names"],
        json!(["player", "pickup"])
    );

    let manifest = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(
        manifest.contains("# The demo, with a project of its own."),
        "the file's comments survive: {manifest}"
    );
    assert!(manifest.contains("[window]"), "{manifest}");
    assert!(manifest.contains("[physics.layers]"), "{manifest}");
    // What was written loads again.
    ackee_project::Project::load(&dir).expect("the manifest still parses");
    assert!(
        !manifest.contains("frame_generation"),
        "a project that never asked for frame generation is not given the key: {manifest}"
    );
    assert_eq!(info["window"]["frameGeneration"], "off");

    // Frame generation is the player's, and a window setting like the rest.
    let result = harness.call(
        "project.set_settings",
        json!({ "window": { "frame_generation": true } }),
    );
    let info = ok(&result);
    assert_eq!(info["window"]["frameGeneration"], "2x");
    assert_eq!(
        info["window"]["width"], 800,
        "the rest of the window is kept"
    );
    let project = ackee_project::Project::load(&dir).expect("the manifest still parses");
    assert!(!project.manifest.window.frame_generation.is_off());

    // The low latency mode (NVIDIA Reflex) likewise: off and absent from the file until asked
    // for, one of three names, and anything else refused with the file left as it was.
    assert_eq!(info["window"]["lowLatency"], "off");
    let manifest = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(!manifest.contains("low_latency"), "{manifest}");
    let result = harness.call(
        "project.set_settings",
        json!({ "window": { "low_latency": "boost" } }),
    );
    let info = ok(&result);
    assert_eq!(info["window"]["lowLatency"], "boost");
    assert_eq!(info["window"]["frameGeneration"], "2x", "the rest is kept");
    let project = ackee_project::Project::load(&dir).expect("the manifest still parses");
    assert_eq!(
        project.manifest.window.low_latency,
        ackee_project::LowLatencySetting::Boost
    );
    let result = harness.call(
        "project.set_settings",
        json!({ "window": { "low_latency": "ultra" } }),
    );
    assert!(
        result.to_string().contains("not `ultra`"),
        "a mode that is not one is refused by name: {result}"
    );
    let project = ackee_project::Project::load(&dir).expect("the manifest still parses");
    assert_eq!(
        project.manifest.window.low_latency,
        ackee_project::LowLatencySetting::Boost
    );

    // Dynamic resolution likewise: off and absent from the file until asked for, then an
    // object of the fields to change, with bad numbers refused.
    assert_eq!(info["window"]["dynamicResolution"]["enabled"], false);
    let manifest = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    assert!(!manifest.contains("dynamic_resolution"), "{manifest}");
    let result = harness.call(
        "project.set_settings",
        json!({ "window": { "dynamic_resolution": { "budget_ms": 8.3, "min": 0.6 } } }),
    );
    let info = ok(&result);
    let dynamic = &info["window"]["dynamicResolution"];
    assert_eq!(dynamic["enabled"], true);
    assert!((dynamic["budgetMs"].as_f64().unwrap() - 8.3).abs() < 1e-5);
    assert!((dynamic["min"].as_f64().unwrap() - 0.6).abs() < 1e-6);
    assert_eq!(dynamic["max"], 1.0);
    let project = ackee_project::Project::load(&dir).expect("the manifest still parses");
    assert!(project.manifest.window.dynamic_resolution.enabled);
    assert_eq!(project.manifest.window.dynamic_resolution.budget_ms, 8.3);
    let result = harness.call(
        "project.set_settings",
        json!({ "window": { "dynamic_resolution": false } }),
    );
    assert_eq!(ok(&result)["window"]["dynamicResolution"]["enabled"], false);
    let project = ackee_project::Project::load(&dir).expect("the manifest still parses");
    assert!(!project.manifest.window.dynamic_resolution.enabled);
    assert_eq!(
        project.manifest.window.dynamic_resolution.budget_ms, 8.3,
        "the numbers are kept while it is off"
    );
    for bad in [
        json!({ "min": 0.1 }),
        json!({ "budget_ms": -1.0 }),
        json!({ "budget": 16.6 }),
        json!("on"),
    ] {
        let message = failed(&harness.call(
            "project.set_settings",
            json!({ "window": { "dynamic_resolution": bad } }),
        ));
        assert!(message.contains("dynamic_resolution"), "{message}");
    }
}

#[test]
fn bad_settings_are_refused_before_anything_is_written() {
    let (dir, _session, mut harness) = harness("bad_settings");
    let before = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();

    let message =
        failed(&harness.call("project.set_settings", json!({ "window": { "width": 0 } })));
    assert!(message.contains("must be positive"), "{message}");

    let message = failed(&harness.call(
        "project.set_settings",
        json!({ "physics_layers": { "names": ["a", "a"] } }),
    ));
    assert!(!message.is_empty(), "a duplicate layer is refused");

    let message = failed(&harness.call(
        "project.set_settings",
        json!({ "physics_layers": { "ignore": [["only one"]] } }),
    ));
    assert!(message.contains("exactly two layer names"), "{message}");

    assert_eq!(
        std::fs::read_to_string(dir.join("ackee.toml")).unwrap(),
        before,
        "a refused change leaves the manifest alone"
    );
}

#[test]
fn the_manifest_is_a_resource() {
    let (_dir, _session, mut harness) = harness("manifest_resource");
    let listed = harness.result("resources/list", json!({}));
    let uris: Vec<&str> = listed["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|entry| entry["uri"].as_str())
        .collect();
    assert!(uris.contains(&"ackee://project/manifest"), "{uris:?}");
    assert!(uris.contains(&"ackee://assets/level.ron"), "{uris:?}");

    let read = harness.result(
        "resources/read",
        json!({ "uri": "ackee://project/manifest" }),
    );
    assert_eq!(read["contents"][0]["mimeType"], "text/toml");
    assert!(
        read["contents"][0]["text"]
            .as_str()
            .expect("text")
            .contains("[project]")
    );

    let read = harness.result(
        "resources/read",
        json!({ "uri": "ackee://assets/level.ron" }),
    );
    assert!(
        read["contents"][0]["text"]
            .as_str()
            .expect("text")
            .contains("entities")
    );
}

// ----- assets.* ----------------------------------------------------------------------------

#[test]
fn assets_are_listed_the_way_the_content_browser_shows_them() {
    let (_dir, _session, mut harness) = harness("list");
    let result = harness.call("assets.list", json!({}));
    let listing = ok(&result);
    let kinds: Vec<&str> = listing["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter_map(|entry| entry["kind"].as_str())
        .collect();
    // Folders first, then files.
    let files = kinds.iter().position(|kind| *kind != "Folder").unwrap_or(0);
    assert!(
        kinds[files..].iter().all(|kind| *kind != "Folder"),
        "{kinds:?}"
    );
    let names: Vec<&str> = listing["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert!(names.contains(&"level.ron"), "{names:?}");
    assert!(names.contains(&"prefabs"), "{names:?}");
    assert!(!names.iter().any(|name| name.contains("prefabs/")));

    // One directory deep.
    let result = harness.call("assets.list", json!({ "path": "prefabs" }));
    let prefabs = ok(&result);
    assert!(
        prefabs["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .all(|entry| entry["kind"] == "Prefab"),
        "{prefabs}"
    );

    // The whole tree, filtered by kind.
    let result = harness.call(
        "assets.list",
        json!({ "recursive": true, "kind": "Material" }),
    );
    let materials = ok(&result);
    let paths: Vec<&str> = materials["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter_map(|entry| entry["path"].as_str())
        .collect();
    assert!(
        paths.iter().any(|path| path.ends_with(".material.ron")),
        "{paths:?}"
    );
    assert!(paths.iter().all(|path| path.contains('/')), "{paths:?}");
}

#[test]
fn a_listing_pages() {
    let (_dir, _session, mut harness) = harness("list_paging");
    let all = harness.call("assets.list", json!({ "recursive": true }));
    let total = ok(&all)["total"].as_u64().expect("a total");
    assert!(total > 3, "the demo has assets: {total}");

    let result = harness.call("assets.list", json!({ "recursive": true, "limit": 2 }));
    let first = ok(&result);
    assert_eq!(first["entries"].as_array().expect("entries").len(), 2);
    assert_eq!(first["nextOffset"], 2);

    let result = harness.call(
        "assets.list",
        json!({ "recursive": true, "offset": 2, "limit": 1000 }),
    );
    let rest = ok(&result);
    assert_eq!(
        rest["entries"].as_array().expect("entries").len() as u64,
        total - 2
    );
    assert!(rest.get("nextOffset").is_none(), "{rest}");
}

#[test]
fn assets_are_read_as_text_or_bytes() {
    let (_dir, _session, mut harness) = harness("read");
    let result = harness.call("assets.read", json!({ "path": "level.ron" }));
    let scene = ok(&result);
    assert_eq!(scene["kind"], "Scene");
    assert_eq!(scene["encoding"], "text");
    assert_eq!(scene["truncated"], false);
    assert!(scene["text"].as_str().expect("text").contains("entities"));

    let result = harness.call("assets.read", json!({ "path": "textures/grid.png" }));
    let texture = ok(&result);
    assert_eq!(texture["kind"], "Texture");
    assert_eq!(texture["encoding"], "base64");
    let bytes = ackee_mcp::base64::decode(texture["data"].as_str().expect("data")).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");

    // A read that is cut short says so, and still returns what it read.
    let result = harness.call(
        "assets.read",
        json!({ "path": "level.ron", "max_bytes": 16 }),
    );
    let short = ok(&result);
    assert_eq!(short["truncated"], true);
    assert_eq!(short["returned"], 16);
    assert!(short["bytes"].as_u64().unwrap() > 16);

    let message = failed(&harness.call("assets.read", json!({ "path": "nowhere.ron" })));
    assert!(message.contains("cannot read"), "{message}");
}

#[test]
fn an_asset_is_parsed_before_it_is_written() {
    let (dir, _session, mut harness) = harness("write");

    // A prefab that does not parse never reaches the disk.
    let message = failed(&harness.call(
        "assets.write",
        json!({ "path": "prefabs/broken.ron", "text": "(name: Some(\"unclosed\"" }),
    ));
    assert!(!message.is_empty(), "{message}");
    assert!(!dir.join("assets/prefabs/broken.ron").exists());

    // Nor does a material the material type's own `parse` turns away: the check is that
    // type's, not a general RON one.
    let message = failed(&harness.call(
        "assets.write",
        json!({
            "path": "materials/odd.material.ron",
            "text": "(asset: Some(\"gold.material.ron\"))",
        }),
    ));
    assert!(
        message.contains("can't use another material file"),
        "{message}"
    );
    assert!(!dir.join("assets/materials/odd.material.ron").exists());

    // A good one does, in a directory that did not exist.
    let result = harness.call(
        "assets.write",
        json!({
            "path": "prefabs/new/marker.ron",
            "text": "(name: Some(\"Marker\"), mesh: Some(Cube))\n",
        }),
    );
    let written = ok(&result);
    assert_eq!(written["kind"], "Prefab");
    assert_eq!(written["path"], "prefabs/new/marker.ron");
    let text_on_disk = std::fs::read_to_string(dir.join("assets/prefabs/new/marker.ron")).unwrap();
    assert!(text_on_disk.contains("Marker"));

    // And it comes back through `assets.read`.
    let result = harness.call("assets.read", json!({ "path": "prefabs/new/marker.ron" }));
    assert_eq!(ok(&result)["text"], text_on_disk);

    // A scene is checked as a scene, and a refused write leaves the file alone.
    let level = std::fs::read_to_string(dir.join("assets/level.ron")).unwrap();
    let message = failed(&harness.call(
        "assets.write",
        json!({ "path": "level.ron", "text": "(entities: 7)" }),
    ));
    assert!(!message.is_empty(), "{message}");
    assert_eq!(
        std::fs::read_to_string(dir.join("assets/level.ron")).unwrap(),
        level
    );

    // A binary asset is not written as text.
    let message = failed(&harness.call(
        "assets.write",
        json!({ "path": "textures/grid.png", "text": "not a png" }),
    ));
    assert!(message.contains("not written as text"), "{message}");

    let message = failed(&harness.call(
        "assets.write",
        json!({ "path": "a.ron", "text": "()", "kind": "Sculpture" }),
    ));
    assert!(message.contains("is not an asset kind"), "{message}");
}

// ----- The sandbox -------------------------------------------------------------------------

#[test]
fn no_tool_reaches_outside_the_project() {
    let dir = project("sandbox");
    let secret = dir.parent().expect("a parent").join("secret.txt");
    std::fs::write(&secret, "not for the assistant").unwrap();
    let (_dir, _session, mut harness) = harness("sandbox");

    for path in [
        "../secret.txt",
        "assets/../../secret.txt",
        "/etc/passwd",
        "C:/Windows/system.ini",
    ] {
        let message = failed(&harness.call("assets.read", json!({ "path": path })));
        assert!(message.contains("stay inside it"), "{path}: {message}");
        let message = failed(&harness.call("assets.list", json!({ "path": path })));
        assert!(message.contains("stay inside it"), "{path}: {message}");
        let message = failed(&harness.call("assets.write", json!({ "path": path, "text": "()" })));
        assert!(message.contains("stay inside it"), "{path}: {message}");
    }
    assert_eq!(
        std::fs::read_to_string(&secret).unwrap(),
        "not for the assistant"
    );

    let answer = harness.request(
        "resources/read",
        json!({ "uri": "ackee://assets/../secret.txt" }),
    );
    assert!(answer.get("error").is_some(), "{answer}");
}

// ----- The table ---------------------------------------------------------------------------

#[test]
fn every_argument_the_tools_declare_is_read() {
    let (_dir, _session, mut harness) = harness("arguments");
    harness.call("project.info", json!({}));
    harness.call(
        "project.set_settings",
        json!({
            "scene": "assets/level.ron",
            "input": "assets/input.ron",
            "window": { "title": "t", "width": 640, "height": 480, "vsync": true },
            "physics_layers": { "names": ["a"], "ignore": [] },
        }),
    );
    harness.call(
        "assets.list",
        json!({ "path": "", "recursive": false, "kind": "Scene", "offset": 0, "limit": 10 }),
    );
    harness.call(
        "assets.read",
        json!({ "path": "level.ron", "max_bytes": 64 }),
    );
    harness.call(
        "assets.write",
        json!({ "path": "notes.ron", "text": "()", "kind": "File" }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_tools_list_is_the_table() {
    let (_dir, _session, mut harness) = harness("table");
    let listed = harness.result("tools/list", json!({}));
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "project.info",
        "project.set_settings",
        "assets.list",
        "assets.read",
        "assets.write",
    ] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }
    let tools: Vec<_> = ackee_mcp::tools::project::TOOLS
        .iter()
        .chain(ackee_mcp::tools::assets::TOOLS)
        .collect();
    assert_eq!(
        ackee_mcp::desc::check_table(&tools),
        Vec::<String>::new(),
        "the description table is sound"
    );
}

/// A read-only server offers nothing that writes.
#[test]
fn read_only_hides_every_tool_that_changes_something() {
    use ackee_mcp::desc::Permission;
    use ackee_mcp::testing::Harness;
    use ackee_mcp::tools::{assets::AssetTools, project::ProjectTools};

    let (_dir, session) = support::session("read_only");
    let mut harness = Harness::with_sets(
        vec![
            Box::new(ProjectTools::new(session.clone())),
            Box::new(AssetTools::new(session)),
        ],
        vec![Permission::Read],
    );
    harness.initialize();
    let listed = harness.result("tools/list", json!({}));
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"assets.read"), "{names:?}");
    assert!(!names.contains(&"assets.write"), "{names:?}");
    assert!(!names.contains(&"project.set_settings"), "{names:?}");

    let result = harness.call("assets.write", json!({ "path": "a.ron", "text": "()" }));
    assert_eq!(result["isError"], true);
    assert!(text(&result).contains("`edit` permission"), "{result}");
}

/// The text block of a structured answer is the same JSON, for clients that read only it.
#[test]
fn structured_answers_carry_their_own_text() {
    let (_dir, _session, mut harness) = harness("structured");
    let result = harness.call("project.info", json!({}));
    let rendered: Value = serde_json::from_str(&text(&result)).expect("the text block is JSON");
    assert_eq!(&rendered, ok(&result));
}
