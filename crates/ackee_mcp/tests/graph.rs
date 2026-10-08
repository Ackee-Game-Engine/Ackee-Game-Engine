//! The `graph.*` tools: building a component graph node by node and compiling it.

mod support;

use serde_json::{Value, json};
use support::{failed, harness, ok};

fn create(harness: &mut ackee_mcp::testing::Harness, path: &str) -> Value {
    let result = harness.call("graph.create", json!({ "path": path }));
    ok(&result).clone()
}

/// The id of the node a call added.
fn node_id(result: &Value) -> u64 {
    ok(result)["node"].as_u64().expect("a node id")
}

#[test]
fn a_component_graph_is_created_and_described() {
    let (dir, _session, mut harness) = harness("graph_create");
    let created = create(&mut harness, "graphs/Door.graph.ron");
    assert_eq!(created["path"], "graphs/Door.graph.ron");
    assert_eq!(created["kind"], "component");
    assert_eq!(created["eventGraphs"], json!(["EventGraph"]));
    assert!(dir.join("graphs/Door.graph.ron").exists());

    // What is written loads.
    let text = std::fs::read_to_string(dir.join("graphs/Door.graph.ron")).unwrap();
    ackee_engine::graph::GraphAsset::parse(&text, std::path::Path::new("Door.graph.ron"))
        .unwrap_or_else(|error| panic!("{error}\n{text}"));

    let message = failed(&harness.call("graph.create", json!({ "path": "graphs/Door.graph.ron" })));
    assert!(message.contains("already exists"), "{message}");
    let message = failed(&harness.call("graph.create", json!({ "path": "graphs/Door.ron" })));
    assert!(message.contains("ends with"), "{message}");

    // A library has no event graph, so a section has to be named.
    let library = create(&mut harness, "graphs/Helpers.graph.ron");
    // `graph.create` makes the new graph the current one.
    assert_eq!(library["kind"], "component");

    let result = harness.call(
        "graph.create",
        json!({ "path": "graphs/Lib.graph.ron", "kind": "function_library" }),
    );
    assert_eq!(ok(&result)["kind"], "function_library");
    let message = failed(&harness.call("graph.describe", json!({})));
    assert!(message.contains("no event graph"), "{message}");
}

#[test]
fn nodes_are_found_placed_and_wired() {
    let (_dir, _session, mut harness) = harness("graph_nodes");
    create(&mut harness, "graphs/Door.graph.ron");

    // The catalog is what the registry offers here.
    let result = harness.call("graph.catalog", json!({ "category": "Flow", "limit": 500 }));
    let catalog = ok(&result);
    let keys: Vec<&str> = catalog["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .filter_map(|node| node["key"].as_str())
        .collect();
    assert!(keys.contains(&"flow.Branch"), "{keys:?}");
    assert_eq!(catalog["section"], "event:EventGraph");

    // Searching finds it by title.
    let result = harness.call("graph.search", json!({ "query": "branch" }));
    let hits = ok(&result);
    assert_eq!(hits["nodes"][0]["key"], "flow.Branch");

    let begin = node_id(&harness.call(
        "graph.add_node",
        json!({ "key": "event.BeginPlay", "pos": [0.0, 0.0] }),
    ));
    let branch = node_id(&harness.call(
        "graph.add_node",
        json!({ "key": "flow.Branch", "pos": [200.0, 0.0] }),
    ));

    // Wiring execution: BeginPlay's output into Branch's input.
    let result = harness.call(
        "graph.connect",
        json!({
            "a": { "node": begin, "pin": "then" },
            "b": { "node": branch, "pin": "exec" },
        }),
    );
    assert_eq!(ok(&result)["a"]["node"], begin);

    let result = harness.call("graph.describe", json!({}));
    let described = ok(&result);
    assert_eq!(
        described["body"]["nodes"].as_array().expect("nodes").len(),
        2
    );
    assert_eq!(
        described["body"]["links"].as_array().expect("links").len(),
        1
    );

    // A wire the registry refuses comes back with its reason.
    let message = failed(&harness.call(
        "graph.connect",
        json!({
            "a": { "node": begin, "pin": "then" },
            "b": { "node": branch, "pin": "Condition" },
        }),
    ));
    assert!(!message.is_empty(), "{message}");

    // Unwiring, moving and removing.
    let result = harness.call(
        "graph.disconnect",
        json!({ "pin": { "node": branch, "pin": "exec" } }),
    );
    assert_eq!(ok(&result)["node"], branch);
    let result = harness.call("graph.describe", json!({}));
    assert!(
        ok(&result)["body"]["links"]
            .as_array()
            .expect("links")
            .is_empty()
    );

    harness.call(
        "graph.move",
        json!({ "nodes": [branch], "delta": [10.0, 5.0] }),
    );
    let result = harness.call("graph.describe", json!({}));
    let moved = ok(&result)["body"]["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .find(|node| node["id"] == json!(branch))
        .expect("the branch")
        .clone();
    assert_eq!(moved["pos"], json!([210.0, 5.0]));

    let result = harness.call("graph.remove", json!({ "nodes": [branch] }));
    assert_eq!(ok(&result)["removed"], json!([branch]));
}

#[test]
fn a_wire_dragged_into_space_picks_the_pin_that_fits() {
    let (_dir, _session, mut harness) = harness("graph_connected");
    create(&mut harness, "graphs/Door.graph.ron");
    let begin = node_id(&harness.call("graph.add_node", json!({ "key": "event.BeginPlay" })));

    // Only nodes with an execution input are offered for BeginPlay's `Then`.
    let result = harness.call(
        "graph.search",
        json!({
            "query": "branch",
            "connect_to": { "node": begin, "pin": "then" },
        }),
    );
    let offered = ok(&result);
    assert!(
        offered["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .any(|node| node["key"] == "flow.Branch"),
        "{offered}"
    );

    let result = harness.call(
        "graph.add_connected_node",
        json!({
            "from": { "node": begin, "pin": "then" },
            "direction": "out",
            "key": "flow.Branch",
            "pos": [200.0, 0.0],
        }),
    );
    let added = ok(&result)["node"].as_u64().expect("a node id");
    let result = harness.call("graph.describe", json!({}));
    let links = ok(&result)["body"]["links"].clone();
    assert_eq!(links[0]["from"]["node"], begin);
    assert_eq!(links[0]["to"]["node"], added);
}

#[test]
fn pin_values_and_node_settings_are_written() {
    let (_dir, _session, mut harness) = harness("graph_values");
    create(&mut harness, "graphs/Door.graph.ron");
    let branch = node_id(&harness.call("graph.add_node", json!({ "key": "flow.Branch" })));

    let result = harness.call(
        "graph.set_pin_value",
        json!({ "pin": { "node": branch, "pin": "Condition" }, "value": true }),
    );
    assert_eq!(ok(&result)["pins"]["Condition"], true);

    // Clearing it falls back to the pin's default.
    let result = harness.call(
        "graph.set_pin_value",
        json!({ "pin": { "node": branch, "pin": "Condition" } }),
    );
    assert!(ok(&result)["pins"].get("Condition").is_none(), "{result}");

    let sequence = node_id(&harness.call("graph.add_node", json!({ "key": "flow.Sequence" })));
    let result = harness.call(
        "graph.set_setting",
        json!({ "node": sequence, "setting": "outputs", "value": 3 }),
    );
    assert_eq!(ok(&result)["settings"]["outputs"], 3.0);

    // A note on a node, and a box around several.
    let result = harness.call(
        "graph.comment",
        json!({ "node": branch, "text": "only once" }),
    );
    assert_eq!(ok(&result)["comment"], "only once");
    let result = harness.call(
        "graph.comment",
        json!({ "nodes": [branch, sequence], "text": "Startup" }),
    );
    assert!(ok(&result)["comment"].is_number(), "{result}");
}

#[test]
fn variables_are_the_components_properties() {
    let (_dir, _session, mut harness) = harness("graph_variables");
    create(&mut harness, "graphs/Door.graph.ron");

    let result = harness.call(
        "graph.add_variable",
        json!({ "name": "speed", "type": "f32", "default": 2.5 }),
    );
    let variable = ok(&result);
    assert_eq!(variable["name"], "speed");
    assert_eq!(variable["type"], "f32");
    assert_eq!(variable["default"], 2.5);

    let result = harness.call(
        "graph.set_variable",
        json!({
            "name": "speed",
            "flags": ["replicated", "save_game"],
            "tooltip": "Metres per second",
            "category": "Motion",
        }),
    );
    let changed = ok(&result);
    assert_eq!(changed["flags"], json!(["replicated", "savegame"]));
    assert_eq!(changed["tooltip"], "Metres per second");

    let message = failed(&harness.call(
        "graph.set_variable",
        json!({ "name": "speed", "flags": ["loud"] }),
    ));
    assert!(message.contains("not a variable flag"), "{message}");

    let result = harness.call(
        "graph.rename_variable",
        json!({ "name": "speed", "to": "rate" }),
    );
    assert_eq!(ok(&result)["name"], "rate");

    let result = harness.call("graph.remove_variable", json!({ "name": "rate" }));
    assert_eq!(ok(&result)["removed"], "rate");

    // A variable a node uses is kept.
    harness.call(
        "graph.add_variable",
        json!({ "name": "open", "type": "bool" }),
    );
    harness.call("graph.add_node", json!({ "key": "self.get.open" }));
    let message = failed(&harness.call("graph.remove_variable", json!({ "name": "open" })));
    assert!(message.contains("used by"), "{message}");

    let message = failed(&harness.call(
        "graph.add_variable",
        json!({ "name": "broken", "type": "array<" }),
    ));
    assert!(!message.is_empty(), "{message}");
}

#[test]
fn functions_and_event_graphs_are_added() {
    let (_dir, _session, mut harness) = harness("graph_functions");
    create(&mut harness, "graphs/Door.graph.ron");

    let result = harness.call("graph.add_function", json!({ "name": "Open" }));
    assert_eq!(ok(&result)["section"], "function:Open");

    let result = harness.call(
        "graph.set_function_signature",
        json!({
            "name": "Open",
            "inputs": [{ "name": "speed", "type": "f32" }],
            "outputs": [{ "name": "done", "type": "bool" }],
            "flags": ["pure"],
        }),
    );
    let signature = ok(&result);
    assert_eq!(signature["inputs"][0]["name"], "speed");
    assert_eq!(signature["outputs"][0]["type"], "bool");
    assert_eq!(signature["flags"], json!(["pure"]));

    let result = harness.call("graph.add_event_graph", json!({ "name": "Tick" }));
    assert_eq!(ok(&result)["section"], "event:Tick");

    // The new sections are there, and a node can go into one.
    let result = harness.call("graph.describe", json!({ "section": "function:Open" }));
    let described = ok(&result);
    assert_eq!(described["functions"], json!(["Open"]));
    assert!(
        !described["body"]["nodes"]
            .as_array()
            .expect("nodes")
            .is_empty()
    );

    let message = failed(&harness.call("graph.describe", json!({ "section": "function:Nope" })));
    assert!(message.contains("has no"), "{message}");
    let message = failed(&harness.call("graph.describe", json!({ "section": "Open" })));
    assert!(message.contains("is not a section"), "{message}");
}

#[test]
fn nodes_are_copied_pasted_and_collapsed() {
    let (_dir, _session, mut harness) = harness("graph_clipboard");
    create(&mut harness, "graphs/Door.graph.ron");
    let begin = node_id(&harness.call("graph.add_node", json!({ "key": "event.BeginPlay" })));
    let log = node_id(&harness.call(
        "graph.add_node",
        json!({ "key": "native.log", "pos": [200.0, 0.0] }),
    ));
    harness.call(
        "graph.connect",
        json!({
            "a": { "node": begin, "pin": "then" },
            "b": { "node": log, "pin": "exec" },
        }),
    );

    let result = harness.call("graph.copy", json!({ "nodes": [log] }));
    let clipboard = ok(&result)["text"].as_str().expect("text").to_string();
    let result = harness.call(
        "graph.paste",
        json!({ "text": clipboard, "pos": [400.0, 0.0] }),
    );
    assert_eq!(ok(&result)["pasted"].as_array().expect("pasted").len(), 1);

    let message = failed(&harness.call("graph.paste", json!({ "text": "not a clipboard" })));
    assert!(message.contains("no graph nodes"), "{message}");

    let result = harness.call(
        "graph.collapse_to_function",
        json!({ "nodes": [log], "name": "Announce" }),
    );
    let collapsed = ok(&result);
    assert_eq!(collapsed["section"], "function:Announce");
    let result = harness.call("graph.describe", json!({}));
    assert_eq!(ok(&result)["functions"], json!(["Announce"]));
}

#[test]
fn a_graph_compiles_saves_and_undoes() {
    let (dir, _session, mut harness) = harness("graph_compile");
    create(&mut harness, "graphs/Door.graph.ron");
    let begin = node_id(&harness.call("graph.add_node", json!({ "key": "event.BeginPlay" })));

    let result = harness.call("graph.compile", json!({}));
    let compiled = ok(&result);
    assert_eq!(compiled["ok"], true, "{compiled}");

    // A node that never runs is reported, with the section and node it is in.
    harness.call(
        "graph.add_node",
        json!({ "key": "native.log", "pos": [0.0, 200.0] }),
    );
    let result = harness.call("graph.compile", json!({}));
    let compiled = ok(&result);
    let diagnostics = compiled["diagnostics"].as_array().expect("diagnostics");
    assert!(!diagnostics.is_empty(), "{compiled}");
    assert_eq!(diagnostics[0]["section"], "event:EventGraph");
    assert!(diagnostics[0]["node"].is_number(), "{compiled}");

    // Undo puts it back, and redo takes it away again.
    let result = harness.call("graph.undo", json!({}));
    assert_eq!(ok(&result)["applied"], true);
    let result = harness.call("graph.describe", json!({}));
    assert_eq!(
        ok(&result)["body"]["nodes"]
            .as_array()
            .expect("nodes")
            .len(),
        1
    );
    harness.call("graph.redo", json!({}));

    let result = harness.call("graph.save", json!({}));
    assert_eq!(ok(&result)["path"], "graphs/Door.graph.ron");
    let text = std::fs::read_to_string(dir.join("graphs/Door.graph.ron")).unwrap();
    assert!(text.contains("event.BeginPlay"), "{text}");
    assert!(text.contains("native.log"), "{text}");
    let _ = begin;

    let result = harness.call("graph.describe", json!({}));
    assert_eq!(ok(&result)["dirty"], false);
}

#[test]
fn a_graph_has_to_be_open() {
    let (_dir, _session, mut harness) = harness("graph_none");
    let message = failed(&harness.call("graph.describe", json!({})));
    assert!(message.contains("no graph is open"), "{message}");

    let message = failed(&harness.call("graph.open", json!({ "path": "graphs/Nope.graph.ron" })));
    assert!(!message.is_empty(), "{message}");

    // Opening one names it for every later call, and a call may name another.
    create(&mut harness, "graphs/A.graph.ron");
    create(&mut harness, "graphs/B.graph.ron");
    let result = harness.call("graph.describe", json!({}));
    assert_eq!(ok(&result)["path"], "graphs/B.graph.ron");
    let result = harness.call("graph.describe", json!({ "graph": "graphs/A.graph.ron" }));
    assert_eq!(ok(&result)["path"], "graphs/A.graph.ron");

    let result = harness.call("graph.list", json!({}));
    assert_eq!(ok(&result)["current"], "graphs/A.graph.ron");
}

#[test]
fn a_graph_path_stays_inside_the_project() {
    let (_dir, _session, mut harness) = harness("graph_sandbox");
    for path in ["../Escape.graph.ron", "/tmp/Escape.graph.ron"] {
        let message = failed(&harness.call("graph.create", json!({ "path": path })));
        assert!(message.contains("stay inside it"), "{path}: {message}");
    }
}

#[test]
fn every_graph_argument_is_read_by_its_handler() {
    let (_dir, _session, mut harness) = harness("graph_arguments");
    create(&mut harness, "graphs/Door.graph.ron");
    let begin = node_id(&harness.call("graph.add_node", json!({ "key": "event.BeginPlay" })));
    let log = node_id(&harness.call(
        "graph.add_node",
        json!({
            "graph": "graphs/Door.graph.ron",
            "section": "event:EventGraph",
            "key": "native.log",
            "pos": [200.0, 0.0],
            "settings": {},
        }),
    ));

    harness.call("graph.list", json!({}));
    harness.call("graph.open", json!({ "path": "graphs/Door.graph.ron" }));
    harness.call(
        "graph.catalog",
        json!({ "section": "event:EventGraph", "category": "Flow", "offset": 0, "limit": 5 }),
    );
    harness.call(
        "graph.search",
        json!({
            "section": "event:EventGraph",
            "query": "log",
            "connect_to": { "node": begin, "pin": "then" },
            "limit": 5,
        }),
    );
    harness.call(
        "graph.add_connected_node",
        json!({
            "from": { "node": begin, "pin": "then" },
            "direction": "out",
            "key": "flow.Branch",
            "pos": [0.0, 300.0],
            "settings": {},
        }),
    );
    harness.call(
        "graph.connect",
        json!({
            "a": { "node": begin, "pin": "then" },
            "b": { "node": log, "pin": "exec" },
        }),
    );
    harness.call(
        "graph.disconnect",
        json!({ "pin": { "node": log, "pin": "exec" } }),
    );
    harness.call("graph.move", json!({ "nodes": [log], "delta": [1.0, 1.0] }));
    harness.call(
        "graph.set_pin_value",
        json!({ "pin": { "node": log, "pin": "Message" }, "value": "hi" }),
    );
    harness.call(
        "graph.set_setting",
        json!({ "node": log, "setting": "x", "value": 1 }),
    );
    harness.call(
        "graph.comment",
        json!({ "node": log, "nodes": [], "text": "note" }),
    );
    harness.call(
        "graph.add_variable",
        json!({ "name": "speed", "type": "f32", "default": 1.0 }),
    );
    harness.call(
        "graph.set_variable",
        json!({
            "name": "speed",
            "type": "f32",
            "default": 2.0,
            "flags": [],
            "tooltip": "t",
            "category": "c",
        }),
    );
    harness.call(
        "graph.rename_variable",
        json!({ "name": "speed", "to": "rate" }),
    );
    harness.call("graph.remove_variable", json!({ "name": "rate" }));
    harness.call("graph.add_function", json!({ "name": "Open" }));
    harness.call(
        "graph.set_function_signature",
        json!({ "name": "Open", "inputs": [], "outputs": [], "flags": [] }),
    );
    harness.call("graph.add_event_graph", json!({ "name": "Tick" }));
    let result = harness.call("graph.copy", json!({ "nodes": [log] }));
    let clipboard = ok(&result)["text"].as_str().expect("text").to_string();
    harness.call(
        "graph.paste",
        json!({ "text": clipboard, "pos": [0.0, 500.0] }),
    );
    harness.call(
        "graph.collapse_to_function",
        json!({ "nodes": [log], "name": "Announce" }),
    );
    harness.call("graph.compile", json!({}));
    harness.call("graph.undo", json!({}));
    harness.call("graph.redo", json!({}));
    harness.call("graph.save", json!({}));
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_graph_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::graph::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}

#[test]
fn an_animation_graph_is_created_read_and_compiled() {
    let (dir, _session, mut harness) = harness("graph_animation");
    // The kind and the suffix have to agree.
    let message = failed(&harness.call(
        "graph.create",
        json!({ "path": "graphs/Locomotion.graph.ron", "kind": "animation" }),
    ));
    assert!(message.contains(".animgraph.ron"), "{message}");
    let message = failed(&harness.call(
        "graph.create",
        json!({ "path": "graphs/Door.animgraph.ron" }),
    ));
    assert!(message.contains(".graph.ron"), "{message}");

    let result = harness.call(
        "graph.create",
        json!({ "path": "graphs/Locomotion.animgraph.ron", "kind": "animation" }),
    );
    let created = ok(&result);
    assert_eq!(created["kind"], "animation");
    assert_eq!(created["eventGraphs"], json!(["EventGraph"]));
    assert!(dir.join("graphs/Locomotion.animgraph.ron").exists());
    let text = std::fs::read_to_string(dir.join("graphs/Locomotion.animgraph.ron")).unwrap();
    assert!(text.contains("kind: Animation"), "{text}");

    // The pose nodes are on offer, and the component-only ones are not.
    let result = harness.call("graph.catalog", json!({ "limit": 500 }));
    let keys: Vec<String> = ok(&result)["nodes"]
        .as_array()
        .expect("nodes")
        .iter()
        .map(|node| node["key"].as_str().unwrap_or_default().to_owned())
        .collect();
    for key in ["anim.Clip", "anim.Blend", "anim.Output", "event.Evaluate"] {
        assert!(keys.contains(&key.to_owned()), "{key} is missing");
    }
    assert!(!keys.contains(&"event.Tick".to_owned()));

    // Evaluate, a clip and the output: an animation graph that compiles.
    let evaluate = node_id(&harness.call("graph.add_node", json!({ "key": "event.Evaluate" })));
    let clip = node_id(&harness.call("graph.add_node", json!({ "key": "anim.Clip" })));
    let output = node_id(&harness.call("graph.add_node", json!({ "key": "anim.Output" })));
    ok(&harness.call(
        "graph.connect",
        json!({
            "a": { "node": evaluate, "pin": "then" },
            "b": { "node": output, "pin": "exec" },
        }),
    ));
    ok(&harness.call(
        "graph.connect",
        json!({
            "a": { "node": clip, "pin": "Pose" },
            "b": { "node": output, "pin": "Pose" },
        }),
    ));
    // A pose pin takes a pose and nothing else.
    let message = failed(&harness.call(
        "graph.connect",
        json!({
            "a": { "node": evaluate, "pin": "DeltaSeconds" },
            "b": { "node": output, "pin": "Pose" },
        }),
    ));
    assert!(message.contains("can't connect"), "{message}");

    let result = harness.call("graph.compile", json!({}));
    let compiled = ok(&result);
    assert_eq!(compiled["ok"], true, "{compiled}");

    // Reopening reports the kind and the state machines it holds.
    ok(&harness.call("graph.save", json!({})));
    let result = harness.call(
        "graph.open",
        json!({ "path": "graphs/Locomotion.animgraph.ron" }),
    );
    let opened = ok(&result);
    assert_eq!(opened["kind"], "animation");
    assert!(opened.get("stateMachines").is_none(), "{opened}");
}

/// Phase 36f: every ABI call has engine nodes or a reason, and an assistant can ask which.
#[test]
fn coverage_names_every_abi_call_with_its_nodes_or_its_reason() {
    let (_dir, _session, mut harness) = harness("graph_coverage");
    let result = harness.call("graph.coverage", json!({ "limit": 1000 }));
    let coverage = ok(&result);
    let calls = coverage["calls"].as_array().expect("the calls");
    assert_eq!(coverage["total"].as_u64(), Some(calls.len() as u64));
    assert!(calls.len() > 150, "the whole ABI");
    for call in calls {
        assert!(
            call["nodes"].as_array().is_some_and(|n| !n.is_empty())
                || call["excluded"].as_str().is_some_and(|why| !why.is_empty()),
            "{call} has neither nodes nor a reason"
        );
    }
    let raycast = harness.call("graph.coverage", json!({ "call": "raycast_layers" }));
    assert_eq!(
        ok(&raycast)["calls"][0]["nodes"],
        json!(["native.raycast_hit"])
    );
    let memory = harness.call("graph.coverage", json!({ "call": "string_release" }));
    assert!(
        ok(&memory)["calls"][0]["excluded"]
            .as_str()
            .is_some_and(|why| why.contains("memory"))
    );
}
