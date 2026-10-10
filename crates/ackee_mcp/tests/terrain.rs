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

const GRAPH: &str = r#"(
    seed: 3,
    world_size: 128.0,
    height_range: 32.0,
    tiles: (2, 2),
    nodes: [
        (name: "hill", op: Mountain(center: (0.5, 0.5), radius: 0.35, height: 0.8)),
        (name: "ground", op: Fbm(frequency: 4.0, octaves: 3)),
        (name: "low", op: Scale(input: "ground", scale: 0.05)),
        (name: "land", op: Add(a: "hill", b: "low")),
        (name: "flow", op: FlowAccumulation(input: "land")),
    ],
    outputs: (height: "land", flow: Some("flow")),
)"#;

/// A terrain built from a stack through the tools: generated from a graph with a seed, painted
/// by rule, its layers hidden, shown, blended, moved and selected, scattered over clear of the
/// scene's colliders with its props placed, collapsed, and the collapse undone as one step.
#[test]
fn a_terrain_is_generated_layered_painted_and_scattered_through_the_tools() {
    let (dir, _session, mut harness) = harness("terrain_stack_tools");
    let result = harness.call(
        "terrain.create",
        json!({ "name": "vale", "tiles": [2, 2], "world_size": 128.0, "height_scale": 32.0 }),
    );
    let vale = ok(&result)["id"].as_i64().expect("an id");
    let height = |harness: &mut ackee_mcp::testing::Harness| {
        let result = harness.call(
            "terrain.height",
            json!({ "entity": vale, "at": [0.0, 0.0] }),
        );
        ok(&result)["height"].as_f64().expect("a height")
    };
    let flat = height(&mut harness);

    // The graph, written and made the stack, with the seed written into it.
    let result = harness.call(
        "terrain.generate",
        json!({ "entity": vale, "graph": "terrain/vale.terraingen.ron", "text": GRAPH, "seed": 11 }),
    );
    let generated = ok(&result).clone();
    assert!(generated["rebuilt"].as_u64().unwrap() > 0, "{generated}");
    assert_eq!(generated["stack"][0]["kind"], "generator");
    let written = std::fs::read_to_string(dir.join("assets/terrain/vale.terraingen.ron")).unwrap();
    assert!(written.contains("seed: 11"), "{written}");
    let hill = height(&mut harness);
    assert!(hill > flat + 5.0, "the hill rose: {flat} -> {hill}");

    // Rules over it: a second layer, reading the generator's flow.
    let result = harness.call(
        "terrain.rules",
        json!({
            "entity": vale,
            "rules": "terrain/vale.rules.ron",
            "text": "(rules: [(layer: 0, slope: Some((30.0, 90.0)), blend: 4.0), (layer: 0, flow: Some((0.8, 1.0)))])",
        }),
    );
    let stack = ok(&result)["stack"].as_array().unwrap().clone();
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[1]["kind"], "rules");

    // The layers: listed, hidden and shown, blended, moved, selected.
    let layers = |harness: &mut ackee_mcp::testing::Harness, args: serde_json::Value| {
        let mut args = args;
        args["entity"] = json!(vale);
        let result = harness.call("terrain.layers", args);
        ok(&result).clone()
    };
    let listed = layers(&mut harness, json!({ "action": "list" }));
    assert_eq!(listed["stack"].as_array().unwrap().len(), 2);
    let hidden = layers(&mut harness, json!({ "action": "hide", "layer": 0 }));
    assert_eq!(hidden["stack"][0]["visible"], false);
    assert!(hidden["rebuilt"].as_u64().unwrap() > 0);
    assert!(
        (height(&mut harness) - flat).abs() < 0.01,
        "hiding the generator flattens the ground"
    );
    let shown = layers(&mut harness, json!({ "action": "show", "layer": 0 }));
    assert_eq!(shown["stack"][0]["visible"], true);
    assert!(
        (height(&mut harness) - hill).abs() < 0.01,
        "showing it brings the hill back"
    );
    let set = layers(
        &mut harness,
        json!({ "action": "set", "layer": 0, "opacity": 0.5, "blend": "max" }),
    );
    assert_eq!(set["stack"][0]["opacity"], 0.5);
    assert_eq!(set["stack"][0]["blend"], "max");
    // The rules read the generator's flow, so they cannot go under it; the stack stays.
    let message = failed(&harness.call(
        "terrain.layers",
        json!({ "entity": vale, "action": "move", "layer": 1, "to": 0 }),
    ));
    assert!(message.contains("no generator below it"), "{message}");
    let listed = layers(&mut harness, json!({ "action": "list" }));
    assert_eq!(listed["stack"][0]["kind"], "generator");
    let selected = layers(&mut harness, json!({ "action": "select", "layer": 1 }));
    assert_eq!(selected["selected"], 1);
    let message = failed(&harness.call(
        "terrain.layers",
        json!({ "entity": vale, "action": "hide", "layer": 7 }),
    ));
    assert!(message.contains("no layer 7"), "{message}");

    // A scatter kept clear of a hut standing on the terrain, its props placed in the scene.
    let result = harness.call(
        "scene.create",
        json!({ "preset": "Physics Cube", "name": "Hut", "position": [10.0, 0.0, 10.0] }),
    );
    ok(&result);
    let result = harness.call(
        "terrain.scatter",
        json!({
            "entity": vale,
            "scatter": "terrain/vale.scatter.ron",
            "text": "(seed: 2, cell: 16.0, layers: [(name: \"crates\", place: Prefab(\"prefabs/crate.ron\"), radius: 3.0, density: 0.3), (name: \"pines\", place: Tree(0), radius: 2.0)])",
            "place_props": true,
            "keep_clear": true,
        }),
    );
    let scattered = ok(&result).clone();
    assert!(scattered["trees"].as_u64().unwrap() > 20, "{scattered}");
    assert!(scattered["props"].as_u64().unwrap() > 0, "{scattered}");
    assert!(scattered["group"].is_i64(), "{scattered}");
    let file = std::fs::read_to_string(dir.join("assets/terrain/vale.scatter.ron")).unwrap();
    assert!(
        file.contains("obstacles"),
        "the hut became an obstacle: {file}"
    );

    // Collapsing flattens the stack into one layer; undo gives every layer back.
    let collapsed = layers(&mut harness, json!({ "action": "collapse" }));
    assert_eq!(collapsed["stack"].as_array().unwrap().len(), 1);
    harness.call("scene.undo", json!({}));
    let listed = layers(&mut harness, json!({ "action": "list" }));
    assert_eq!(listed["stack"].as_array().unwrap().len(), 3);
}

/// A graph that does not check, or a file outside the terrain's folder, is refused with what
/// is wrong, and the stack is left as it was.
#[test]
fn bad_stack_files_are_refused() {
    let (_dir, _session, mut harness) = harness("terrain_stack_refusals");
    let result = harness.call(
        "terrain.create",
        json!({ "name": "vale", "tiles": [2, 2], "world_size": 128.0, "height_scale": 32.0 }),
    );
    let vale = ok(&result)["id"].as_i64().expect("an id");
    let message = failed(&harness.call(
        "terrain.generate",
        json!({
            "entity": vale,
            "graph": "terrain/broken.terraingen.ron",
            "text": "(seed: 1, world_size: 128.0, height_range: 32.0, tiles: (2, 2), nodes: [(name: \"a\", op: Blur(input: \"nowhere\", radius: 1))], outputs: (height: \"a\"))",
        }),
    ));
    assert!(message.contains("nowhere"), "{message}");
    let message = failed(&harness.call(
        "terrain.generate",
        json!({ "entity": vale, "graph": "elsewhere.terraingen.ron", "text": GRAPH }),
    ));
    assert!(message.contains("beside or below"), "{message}");
    let result = harness.call(
        "terrain.layers",
        json!({ "entity": vale, "action": "list" }),
    );
    assert!(ok(&result)["stack"].as_array().unwrap().is_empty());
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
    // The stack's tools, on a terrain of their own (the graph is 2 × 2 tiles).
    let result = harness.call(
        "terrain.create",
        json!({ "name": "vale", "tiles": [2, 2], "world_size": 128.0, "height_scale": 32.0 }),
    );
    let vale = ok(&result)["id"].as_i64().expect("an id");
    harness.call(
        "terrain.generate",
        json!({ "entity": vale, "graph": "terrain/vale.terraingen.ron", "text": GRAPH, "seed": 4 }),
    );
    harness.call(
        "terrain.rules",
        json!({ "entity": vale, "rules": "terrain/vale.rules.ron", "text": "(rules: [])" }),
    );
    harness.call(
        "terrain.scatter",
        json!({
            "entity": vale,
            "scatter": "terrain/vale.scatter.ron",
            "text": "(seed: 1, layers: [(name: \"p\", place: Tree(0), radius: 4.0)])",
            "place_props": false,
            "keep_clear": false,
        }),
    );
    harness.call(
        "terrain.layers",
        json!({ "entity": vale, "action": "set", "layer": 0, "opacity": 1.0, "blend": "alpha" }),
    );
    harness.call(
        "terrain.layers",
        json!({ "entity": vale, "action": "move", "layer": 2, "to": 1 }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_terrain_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::terrain::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
