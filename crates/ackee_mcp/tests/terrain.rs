//! The `terrain.*` tools: making a terrain, sculpting it with the editor's brush, and
//! moving its heights through a heightmap.

mod support;

use serde_json::json;
use support::{failed, harness, ok};

/// Creates a small terrain and returns its scene id.
fn terrain(harness: &mut ackee_mcp::testing::Harness, name: &str) -> i64 {
    let result = harness.call(
        "terrain.create",
        json!({ "name": name, "tiles": [1, 1], "world_size": 64.0, "height_scale": 32.0 }),
    );
    ok(&result)["id"].as_i64().expect("an id")
}

#[test]
fn a_terrain_is_created_and_listed() {
    let (dir, _session, mut harness) = harness("terrain_create");
    let result = harness.call("terrain.list", json!({}));
    assert!(
        ok(&result)["terrains"]
            .as_array()
            .expect("terrains")
            .is_empty()
    );

    let island = terrain(&mut harness, "island");
    assert!(dir.join("assets/terrain/island.terrain.ron").exists());

    let result = harness.call("terrain.list", json!({}));
    let listing = ok(&result);
    let first = &listing["terrains"][0];
    assert_eq!(first["id"], island);
    assert_eq!(first["name"], "island");
    assert_eq!(first["asset"], "terrain/island.terrain.ron");
    assert_eq!(first["worldSize"], 64.0);
    assert_eq!(first["heightScale"], 32.0);
    assert!(first["manifest"].is_object(), "{first}");

    // The same name twice, and names that are really paths, are refused.
    let message = failed(&harness.call("terrain.create", json!({ "name": "island" })));
    assert!(message.contains("already exists"), "{message}");
    let message = failed(&harness.call("terrain.create", json!({ "name": "sub/island" })));
    assert!(message.contains("not a valid terrain name"), "{message}");
}

#[test]
fn the_brush_raises_the_ground_and_a_stroke_is_one_undo_step() {
    let (_dir, _session, mut harness) = harness("terrain_brush");
    let island = terrain(&mut harness, "island");

    let result = harness.call(
        "terrain.height",
        json!({ "entity": island, "at": [0.0, 0.0] }),
    );
    let before = ok(&result)["height"].as_f64().expect("a height");

    let result = harness.call(
        "terrain.dab",
        json!({
            "entity": island,
            "at": [0.0, 0.0],
            "amount": 1.0,
            "brush": { "tool": "raise", "radius": 12.0, "strength": 1.0, "hardness": 0.5 },
        }),
    );
    let dabbed = ok(&result);
    assert_eq!(dabbed["points"], 1);
    assert_eq!(dabbed["undo"], "Raise terrain");

    let result = harness.call(
        "terrain.height",
        json!({ "entity": island, "at": [0.0, 0.0] }),
    );
    let after = ok(&result)["height"].as_f64().expect("a height");
    assert!(after > before, "the ground rose: {before} -> {after}");

    // A stroke of several points is one step in the history.
    let steps = |harness: &mut ackee_mcp::testing::Harness| {
        let result = harness.call("scene.history", json!({}));
        ok(&result)["stack"].as_array().expect("a stack").len()
    };
    let before_steps = steps(&mut harness);
    let result = harness.call(
        "terrain.stroke",
        json!({
            "entity": island,
            "points": [[4.0, 0.0], [6.0, 0.0], [8.0, 0.0], [10.0, 0.0]],
            "brush": { "tool": "raise", "radius": 6.0, "strength": 1.0 },
        }),
    );
    assert_eq!(ok(&result)["points"], 4);
    assert_eq!(steps(&mut harness), before_steps + 1, "one undo step");

    let result = harness.call("scene.undo", json!({}));
    assert_eq!(ok(&result)["applied"], "Raise terrain");
}

#[test]
fn a_brush_the_engine_does_not_have_is_refused() {
    let (_dir, _session, mut harness) = harness("terrain_brush_names");
    let island = terrain(&mut harness, "island");

    // The table lists the brush tools, so a name that is not one never reaches the handler.
    let answer = harness.request(
        "tools/call",
        json!({
            "name": "terrain.dab",
            "arguments": { "entity": island, "at": [0.0, 0.0], "brush": { "tool": "melt" } },
        }),
    );
    assert_eq!(
        answer
            .pointer("/error/code")
            .and_then(serde_json::Value::as_i64),
        Some(ackee_mcp::jsonrpc::INVALID_PARAMS),
        "{answer}"
    );
    assert!(
        answer["error"]["message"]
            .as_str()
            .expect("a message")
            .contains("must be one of raise"),
        "{answer}"
    );

    let message = failed(&harness.call(
        "terrain.dab",
        json!({ "entity": island, "at": [0.0], "brush": { "tool": "raise" } }),
    ));
    assert!(message.contains("[x, z]"), "{message}");

    // Only a terrain can be sculpted.
    let result = harness.call("scene.hierarchy", json!({ "limit": 1000 }));
    let floor = ok(&result)["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["label"] == "Floor")
        .expect("Floor")["id"]
        .as_i64()
        .expect("an id");
    let message = failed(&harness.call(
        "terrain.dab",
        json!({ "entity": floor, "at": [0.0, 0.0], "brush": { "tool": "raise" } }),
    ));
    assert!(message.contains("is not a terrain"), "{message}");

    let message = failed(&harness.call(
        "terrain.stroke",
        json!({ "entity": island, "points": [], "brush": { "tool": "raise" } }),
    ));
    assert!(message.contains("at least one point"), "{message}");
}

#[test]
fn heights_go_out_to_a_heightmap_and_come_back() {
    let (dir, _session, mut harness) = harness("terrain_heightmap");
    let island = terrain(&mut harness, "island");
    harness.call(
        "terrain.stroke",
        json!({
            "entity": island,
            "points": [[0.0, 0.0], [4.0, 4.0]],
            "brush": { "tool": "raise", "radius": 10.0, "strength": 1.0 },
        }),
    );
    let result = harness.call(
        "terrain.height",
        json!({ "entity": island, "at": [0.0, 0.0] }),
    );
    let sculpted = ok(&result)["height"].as_f64().expect("a height");

    let result = harness.call(
        "terrain.export_heightmap",
        json!({ "entity": island, "path": "terrain/island_heights.png" }),
    );
    assert_eq!(ok(&result)["path"], "terrain/island_heights.png");
    assert!(dir.join("assets/terrain/island_heights.png").exists());

    // Flatten it, then read the heights back in.
    harness.call(
        "terrain.stroke",
        json!({
            "entity": island,
            "points": [[0.0, 0.0]],
            "brush": { "tool": "lower", "radius": 32.0, "strength": 1.0 },
        }),
    );
    let result = harness.call(
        "terrain.import_heightmap",
        json!({ "entity": island, "path": "terrain/island_heights.png" }),
    );
    assert_eq!(ok(&result)["entity"], island);

    let result = harness.call(
        "terrain.height",
        json!({ "entity": island, "at": [0.0, 0.0] }),
    );
    let restored = ok(&result)["height"].as_f64().expect("a height");
    assert!(
        (restored - sculpted).abs() < 0.5,
        "the heightmap brought the shape back: {sculpted} -> {restored}"
    );

    let message = failed(&harness.call(
        "terrain.import_heightmap",
        json!({ "entity": island, "path": "../outside.png" }),
    ));
    assert!(message.contains("stay inside it"), "{message}");
}

#[test]
fn every_terrain_argument_is_read_by_its_handler() {
    let (_dir, _session, mut harness) = harness("terrain_arguments");
    let island = terrain(&mut harness, "island");
    harness.call("terrain.list", json!({}));
    harness.call(
        "terrain.height",
        json!({ "entity": island, "at": [0.0, 0.0] }),
    );
    harness.call(
        "terrain.dab",
        json!({
            "entity": island,
            "at": [0.0, 0.0],
            "amount": 1.0,
            "brush": {
                "tool": "noise",
                "radius": 8.0,
                "strength": 0.5,
                "hardness": 0.3,
                "layer": 0,
                "spacing": 6.0,
                "noise_size": 12.0,
                "seed": 3,
            },
        }),
    );
    harness.call(
        "terrain.stroke",
        json!({
            "entity": island,
            "points": [[0.0, 0.0]],
            "amount": 1.0,
            "brush": { "tool": "paint", "layer": 0 },
        }),
    );
    harness.call(
        "terrain.export_heightmap",
        json!({ "entity": island, "path": "terrain/out.png" }),
    );
    harness.call(
        "terrain.import_heightmap",
        json!({ "entity": island, "path": "terrain/out.png" }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_terrain_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::terrain::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
