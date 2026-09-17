//! The `code.*` tools and `api.reference`: scaffolding a component in each language, the
//! source tree, and what gameplay code can reach.

mod support;

use serde_json::json;
use support::{failed, harness, harness_with, ok};

#[test]
fn a_rust_component_is_written_and_registered() {
    let (dir, _session, mut harness) = harness("scaffold_rust");
    let result = harness.call(
        "code.scaffold_component",
        json!({
            "name": "Pickup",
            "doc": "Gives the player points and disappears.",
            "properties": [
                { "name": "points", "type": "i32", "default": 5, "doc": "What it is worth" },
                { "name": "spin", "type": "f32", "default": 90.0 },
            ],
            "functions": [
                { "name": "collect", "params": [{ "name": "by", "type": "entity" }], "returns": "bool" },
            ],
            "events": [{ "name": "collected", "params": [{ "name": "points", "type": "i32" }] }],
        }),
    );
    let written = ok(&result);
    assert_eq!(written["path"], "src/pickup.rs");
    assert_eq!(written["language"], "Rust");
    assert_eq!(written["registered"]["file"], "src/lib.rs");

    let source = std::fs::read_to_string(dir.join("src/pickup.rs")).unwrap();
    assert!(source.contains("pub struct Pickup {"), "{source}");
    assert!(source.contains("pub points: i32,"), "{source}");
    assert!(
        source.contains("#[event(collected(points: i32))]"),
        "{source}"
    );

    // The module declares it and lists it.
    let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
    assert!(lib.contains("mod pickup;"), "{lib}");
    assert!(lib.contains("pub use pickup::Pickup;"), "{lib}");
    assert!(
        lib.contains("ackee::module!(\"assistant_demo\", [Pickup]);"),
        "{lib}"
    );
    assert!(lib.starts_with("//! The demo's gameplay."), "{lib}");

    // The same name twice is refused rather than overwriting the file.
    let message = failed(&harness.call("code.scaffold_component", json!({ "name": "Pickup" })));
    assert!(message.contains("already exists"), "{message}");
}

#[test]
fn a_cpp_component_is_written_and_added_to_cmake() {
    let (dir, _session, mut harness) = harness("scaffold_cpp");
    let result = harness.call(
        "code.scaffold_component",
        json!({
            "name": "Pickup",
            "language": "cpp",
            "properties": [{ "name": "points", "type": "i32", "default": 5 }],
            "functions": [{ "name": "collect", "returns": "bool" }],
            "events": [{ "name": "collected", "params": [{ "name": "points", "type": "i32" }] }],
        }),
    );
    let written = ok(&result);
    assert_eq!(written["path"], "src/pickup.cpp");
    assert_eq!(written["language"], "C++");

    let source = std::fs::read_to_string(dir.join("src/pickup.cpp")).unwrap();
    assert!(source.contains("ACKEE_COMPONENT(Pickup)"), "{source}");
    assert!(
        source.contains("ACKEE_PROPERTY(std::int32_t, points) = 5;"),
        "{source}"
    );
    assert!(source.contains("ACKEE_REGISTER(Pickup);"), "{source}");

    let lists = std::fs::read_to_string(dir.join("CMakeLists.txt")).unwrap();
    assert!(lists.contains("SOURCES src/pickup.cpp"), "{lists}");
}

#[test]
fn a_graph_component_is_written_and_loads() {
    let (dir, _session, mut harness) = harness("scaffold_graph");
    let result = harness.call(
        "code.scaffold_component",
        json!({
            "name": "Pickup",
            "language": "graph",
            "properties": [
                { "name": "points", "type": "i32", "default": 5 },
                { "name": "label", "type": "string", "default": "coin" },
            ],
            "functions": [{ "name": "collect", "returns": "bool" }],
        }),
    );
    let written = ok(&result);
    assert_eq!(written["path"], "graphs/Pickup.graph.ron");

    let text = std::fs::read_to_string(dir.join("graphs/Pickup.graph.ron")).unwrap();
    let asset = ackee_engine::graph::GraphAsset::parse(
        &text,
        std::path::Path::new("graphs/Pickup.graph.ron"),
    )
    .unwrap_or_else(|error| panic!("{error}\n{text}"));
    assert_eq!(asset.variables.len(), 2);
    assert_eq!(asset.functions.len(), 1);
}

#[test]
fn a_component_the_scaffolder_cannot_write_is_refused() {
    let (_dir, _session, mut harness) = harness("scaffold_bad");
    for (name, ty, what) in [
        ("9Lives", "f32", "not a component name"),
        ("Fine", "matrix", "is not a type"),
    ] {
        let message = failed(&harness.call(
            "code.scaffold_component",
            json!({ "name": name, "properties": [{ "name": "x", "type": ty }] }),
        ));
        assert!(!message.is_empty(), "{name}/{ty}: {what}");
    }
}

// ----- The source tree -------------------------------------------------------------------------

#[test]
fn the_source_tree_is_listed_read_written_and_deleted() {
    let (dir, _session, mut harness) = harness("source_tree");
    // Build output is not source, and neither are the project's assets.
    std::fs::create_dir_all(dir.join("target/debug")).unwrap();
    std::fs::write(dir.join("target/debug/leftover.rs"), "// old").unwrap();

    let result = harness.call("code.list", json!({}));
    let listing = ok(&result);
    let paths: Vec<&str> = listing["files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();
    assert!(paths.contains(&"src/lib.rs"), "{paths:?}");
    assert!(paths.contains(&"ackee.toml"), "{paths:?}");
    assert!(paths.contains(&"CMakeLists.txt"), "{paths:?}");
    assert!(
        !paths.iter().any(|path| path.starts_with("target/")),
        "{paths:?}"
    );
    assert!(
        !paths.iter().any(|path| path.starts_with("assets/")),
        "{paths:?}"
    );

    let result = harness.call("code.read", json!({ "path": "src/lib.rs" }));
    let read = ok(&result);
    assert!(read["text"].as_str().expect("text").contains("module!"));
    assert_eq!(read["truncated"], false);

    let result = harness.call(
        "code.write",
        json!({ "path": "src/helpers.rs", "text": "//! Helpers.\npub fn two() -> i32 { 2 }\n" }),
    );
    assert_eq!(ok(&result)["path"], "src/helpers.rs");
    assert!(dir.join("src/helpers.rs").exists());

    let result = harness.call("code.delete", json!({ "path": "src/helpers.rs" }));
    assert_eq!(ok(&result)["deleted"], "src/helpers.rs");
    assert!(!dir.join("src/helpers.rs").exists());

    // A graph is parsed before it is written.
    let message = failed(&harness.call(
        "code.write",
        json!({ "path": "graphs/Broken.graph.ron", "text": "(version: 1, kind: Nope)" }),
    ));
    assert!(!message.is_empty(), "{message}");
    assert!(!dir.join("graphs/Broken.graph.ron").exists());
}

#[test]
fn the_source_tools_reach_only_the_source_tree() {
    let (_dir, _session, mut harness) = harness("source_sandbox");
    for path in ["../secret.rs", "/etc/passwd", "C:/Windows/system.ini"] {
        let message = failed(&harness.call("code.read", json!({ "path": path })));
        assert!(message.contains("stay inside it"), "{path}: {message}");
    }
    // Assets belong to `assets.*`, build output to nobody.
    let message = failed(&harness.call("code.read", json!({ "path": "assets/level.ron" })));
    assert!(message.contains("is an asset"), "{message}");
    let message = failed(&harness.call(
        "code.write",
        json!({ "path": "target/debug/x.rs", "text": "" }),
    ));
    assert!(message.contains("build output"), "{message}");
    // A file the source tree does not hold.
    let message =
        failed(&harness.call("code.write", json!({ "path": "src/notes.pdf", "text": "" })));
    assert!(message.contains("not a source file"), "{message}");
}

#[test]
fn building_without_the_ackee_tool_says_so() {
    let (_dir, _session, mut harness) = harness("build_missing");
    // The test binary is not beside `ackee`, so the tool cannot run a build; it says which
    // is missing rather than failing silently. `crates/ackee_cli/tests/cli.rs` runs the
    // real thing through the `ackee mcp` binary.
    let result = harness.call("code.build", json!({}));
    if result["isError"] == true {
        let message = support::text(&result);
        assert!(message.contains("`ackee` tool"), "{message}");
    }
}

// ----- The gameplay API -------------------------------------------------------------------------

#[test]
fn the_api_reference_names_the_loaded_components_and_the_engines_functions() {
    let (_dir, _session, mut harness) = harness_with("api", vec![support::demo_module()]);
    let result = harness.call("api.reference", json!({}));
    let reference = ok(&result);

    let components = reference["components"].as_array().expect("components");
    let score = components
        .iter()
        .find(|component| component["type"] == "ScoreManager")
        .unwrap_or_else(|| panic!("ScoreManager in {components:?}"));
    assert_eq!(score["qualified"], "demo_rust.ScoreManager");
    assert!(
        score["properties"]
            .as_array()
            .expect("properties")
            .iter()
            .any(|property| property["name"] == "total"),
        "{score}"
    );

    let natives = reference["natives"].as_array().expect("natives");
    assert!(!natives.is_empty());
    assert!(
        natives.iter().any(|native| native["key"]
            .as_str()
            .is_some_and(|key| key.starts_with("flow."))),
        "the built-in flow nodes are there"
    );

    // Searching narrows both halves.
    let result = harness.call(
        "api.reference",
        json!({ "search": "score", "what": "components" }),
    );
    let searched = ok(&result);
    assert_eq!(
        searched["components"].as_array().expect("components").len(),
        1
    );
    assert!(searched.get("natives").is_none(), "{searched}");
}

#[test]
fn reflection_is_a_resource() {
    let (_dir, _session, mut harness) = harness_with("reflection", vec![support::demo_module()]);
    let read = harness.result(
        "resources/read",
        json!({ "uri": "ackee://reflection/components" }),
    );
    let text = read["contents"][0]["text"].as_str().expect("text");
    assert!(text.contains("ScoreManager"), "{text}");
    assert_eq!(read["contents"][0]["mimeType"], "application/json");

    let read = harness.result(
        "resources/read",
        json!({ "uri": "ackee://reflection/natives" }),
    );
    assert!(
        read["contents"][0]["text"]
            .as_str()
            .expect("text")
            .contains("flow."),
    );
}

// ----- Prompts ----------------------------------------------------------------------------------

#[test]
fn the_prompts_carry_the_parity_rules() {
    let (_dir, _session, mut harness) = harness("prompts");
    let listed = harness.result("prompts/list", json!({}));
    let names: Vec<&str> = listed["prompts"]
        .as_array()
        .expect("prompts")
        .iter()
        .filter_map(|prompt| prompt["name"].as_str())
        .collect();
    for expected in [
        "add a gameplay component",
        "write a graph",
        "port this component to the other language",
    ] {
        assert!(names.contains(&expected), "{expected} in {names:?}");
    }

    let got = harness.result(
        "prompts/get",
        json!({
            "name": "port this component to the other language",
            "arguments": { "component": "Pickup" },
        }),
    );
    let text = got["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("Pickup"), "{text}");
    assert!(text.contains("looking_at"), "the parity rules: {text}");
    assert!(text.contains("test.parity"), "{text}");

    let got = harness.result(
        "prompts/get",
        json!({ "name": "add a gameplay component", "arguments": {} }),
    );
    let text = got["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("Rust"), "the project's language: {text}");
    assert!(text.contains("code.scaffold_component"), "{text}");
}

// ----- The table ----------------------------------------------------------------------------------

#[test]
fn every_code_argument_is_read_by_its_handler() {
    let (_dir, _session, mut harness) = harness("code_arguments");
    harness.call(
        "code.scaffold_component",
        json!({
            "name": "Pickup",
            "doc": "A pickup.",
            "properties": [{ "name": "points", "type": "i32", "default": 1, "doc": "Worth" }],
            "functions": [{ "name": "collect", "params": [], "returns": "bool", "doc": "Take it" }],
            "events": [{ "name": "collected", "params": [], "doc": "Taken" }],
            "language": "rust",
        }),
    );
    harness.call(
        "code.list",
        json!({ "path": "src", "offset": 0, "limit": 10 }),
    );
    harness.call(
        "code.read",
        json!({ "path": "src/lib.rs", "max_bytes": 64 }),
    );
    harness.call(
        "code.write",
        json!({ "path": "src/x.rs", "text": "// x\n" }),
    );
    harness.call("code.delete", json!({ "path": "src/x.rs" }));
    harness.call("code.build", json!({ "output": true }));
    harness.call("code.reload", json!({}));
    harness.call(
        "api.reference",
        json!({ "search": "pickup", "what": "all" }),
    );
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_code_table_is_sound() {
    let tools: Vec<_> = ackee_mcp::tools::code::TOOLS.iter().collect();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
}
