//! The graph interop sample (`samples/graph_interop_*`) as graph nodes: the `Keypad` from C++
//! and from Rust must give graphs identical nodes (the registry snapshot), and the door graphs
//! must load against either. The sample's behaviour is compared by `tests/parity.rs`.
//!
//! C++ is skipped when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod support;

use std::path::Path;

use ackee_engine::graph::{GraphAsset, GraphContext, Node, NodeId, Section};
use ackee_engine::prelude::*;

/// Every node of the `Keypad` and the `Easing` library, and the `Door` graph's functions, with
/// a module and the door graphs loaded, as `category: signature` with the module name
/// replaced by `<module>`.
fn snapshot(module: &Path, name: &str) -> Vec<String> {
    let graphs = support::root().join("samples/graph_interop_assets/graphs");
    let mut app = App::new();
    app.load_module(module).unwrap_or_else(|e| panic!("{e}"));
    app.load_graph_module("vault", &graphs)
        .unwrap_or_else(|e| panic!("{e}"));
    let world = app.world();
    let host = world.resource::<ScriptHost>().unwrap();
    let registry = host.graph_registry(world);

    let asset = GraphAsset::parse(
        "(version: 1, kind: Component)",
        Path::new("Probe.graph.ron"),
    )
    .unwrap();
    let section = Section::EventGraph("EventGraph".into());
    let ctx = GraphContext::new(&asset, &section);
    let mut lines: Vec<String> = registry
        .catalog(&ctx)
        .into_iter()
        .filter(|entry| {
            entry.category.ends_with(".Keypad")
                || entry.category == "Libraries|Easing"
                || entry.key.starts_with("call.vault.Door.")
        })
        .map(|entry| {
            let mut node = Node::new(NodeId(1), entry.key, [0.0, 0.0]);
            node.settings = entry.settings;
            let def = registry
                .resolve(&node, &ctx)
                .unwrap_or_else(|e| panic!("{}: {e:?}", node.key));
            format!("{}: {}", def.category, def.signature()).replace(name, "<module>")
        })
        .collect();
    lines.sort();
    lines
}

const EXPECTED: &[&str] = &[
    "Components|<module>.Keypad: call.<module>.Keypad.check_code(exec, Target: entity, code: i32) -> (then, Result: bool)",
    "Components|<module>.Keypad: get.<module>.Keypad.attempts(Target: entity) -> (Value: i32)",
    "Components|<module>.Keypad: get.<module>.Keypad.code(Target: entity) -> (Value: i32)",
    "Components|<module>.Keypad: get.<module>.Keypad.door_progress(Target: entity) -> (Value: f32)",
    "Components|<module>.Keypad: get.<module>.Keypad.unlocked(Target: entity) -> (Value: bool)",
    "Components|<module>.Keypad: set.<module>.Keypad.attempts(exec, Target: entity, Value: i32) -> (then, Value: i32)",
    "Components|<module>.Keypad: set.<module>.Keypad.code(exec, Target: entity, Value: i32) -> (then, Value: i32)",
    "Components|<module>.Keypad: set.<module>.Keypad.door_progress(exec, Target: entity, Value: f32) -> (then, Value: f32)",
    "Components|<module>.Keypad: set.<module>.Keypad.unlocked(exec, Target: entity, Value: bool) -> (then, Value: bool)",
    "Components|vault.Door: call.vault.Door.Progress(Target: entity) -> (progress: f32)",
    "Events|<module>.Keypad: on.<module>.Keypad.code_accepted() -> (then, attempts: i32)",
    "Events|<module>.Keypad: on.<module>.Keypad.code_rejected() -> (then, attempts: i32)",
    "Libraries|Easing: call.Easing.SmoothStep(t: f32) -> (eased: f32)",
];

#[test]
fn keypad_nodes_are_identical_from_cpp_and_rust() {
    let rust = snapshot(
        &support::rust_module("graph_interop_rust"),
        "graph_interop_rust",
    );
    assert_eq!(rust, EXPECTED, "the Rust Keypad's nodes changed");
    if let Some(module) = support::cpp_module("graph_interop_cpp") {
        let cpp = snapshot(&module, "graph_interop_cpp");
        assert_eq!(
            cpp, rust,
            "the C++ and Rust Keypads give graphs different nodes"
        );
    }
}
