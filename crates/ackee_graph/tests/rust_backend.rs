//! The Rust backend: the same typed graph the VM runs, emitted as Rust source.
//!
//! These check what the backend *writes*, not what it runs -- running it needs the module
//! toolchain, which `ackee_cli`'s suite has. What matters here is that the source says what
//! the graph means, and that a node the backend cannot express is an error rather than a
//! guess.

use ackee_graph::compile::compile_rust;
use ackee_graph::{GraphAsset, NodeRegistry};
use ackee_reflect::{FunctionDesc, FunctionFlags, ParamDesc, TypeDesc};
use ackee_scene::reflected::EngineComponents;

fn function(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
) -> FunctionDesc {
    FunctionDesc {
        name: name.to_owned(),
        flags: flags | FunctionFlags::GRAPH_CALLABLE,
        params: params
            .iter()
            .map(|(name, ty)| ParamDesc {
                name: (*name).to_owned(),
                ty: ty.clone(),
            })
            .collect(),
        returns,
    }
}

/// The engine functions the spinner uses, as the host describes them.
fn registry() -> NodeRegistry {
    let pure = FunctionFlags::PURE;
    let mut registry = NodeRegistry::with_builtins();
    registry.add_natives(&[
        function("elapsed", pure, &[], Some(TypeDesc::F64)),
        function(
            "location",
            pure,
            &[("entity", TypeDesc::Entity)],
            Some(TypeDesc::Vec3),
        ),
        function(
            "rotation",
            pure,
            &[("entity", TypeDesc::Entity)],
            Some(TypeDesc::Quat),
        ),
        function(
            "set_pose",
            FunctionFlags::default(),
            &[
                ("entity", TypeDesc::Entity),
                ("location", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
            ],
            None,
        ),
        function("unmapped", FunctionFlags::default(), &[], None),
    ]);
    registry.add_engine_components(&EngineComponents::with_scene_components());
    registry
}

fn spinner() -> GraphAsset {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/spinner_graph/graphs/Spinner.graph.ron");
    GraphAsset::load(&path).expect("the spinner graph parses")
}

#[test]
fn the_spinner_graph_becomes_a_rust_component() {
    let out = compile_rust("Spinner", &spinner(), &registry());
    let errors: Vec<_> = out
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(ToString::to_string)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let source = out.source.expect("source").source;

    // The graph's variables are the component's properties, with the graph's defaults.
    assert!(source.contains("pub struct Spinner"), "{source}");
    for property in ["degrees_per_second", "bob_height", "bob_speed"] {
        assert!(
            source.contains(&format!("{property}: f32")),
            "`{property}` is a property\n{source}"
        );
    }
    assert!(source.contains("90.0f32"), "the spin default\n{source}");

    // The tick, with the engine calls the graph makes and no others.
    assert!(source.contains("fn on_tick"), "{source}");
    assert!(source.contains("ctx.elapsed()"), "{source}");
    assert!(source.contains("ctx.set_transform(&__t)"), "{source}");
    assert!(
        source.contains("to_radians") && source.contains("Quat::from_rotation_y"),
        "the spin arithmetic\n{source}"
    );
    assert!(source.contains("sin()"), "the bob arithmetic\n{source}");
    assert!(
        source.contains("ackee::module!(\"Spinner\", [Spinner]);"),
        "{source}"
    );
}

#[test]
fn a_node_the_backend_cannot_express_is_an_error_not_a_guess() {
    let text = r#"(
    version: 1,
    kind: Component,
    event_graphs: [(
        name: "EventGraph",
        nodes: [
            (id: 1, key: "event.Tick", pos: (0.0, 0.0)),
            (id: 2, key: "native.unmapped", pos: (200.0, 0.0)),
        ],
        links: [(from: (1, "then"), to: (2, "exec"))],
    )],
)"#;
    let asset = GraphAsset::parse(text, std::path::Path::new("Probe.graph.ron")).unwrap();
    let out = compile_rust("Probe", &asset, &registry());
    assert!(out.source.is_none(), "nothing is emitted");
    let messages: Vec<String> = out.diagnostics.iter().map(ToString::to_string).collect();
    assert!(
        messages.iter().any(|m| m.contains("unmapped")),
        "the error names the engine function it has no Rust for: {messages:#?}"
    );
}

/// Prints the emitted source, for reading it by eye against the graph.
/// `cargo test -p ackee_graph --test rust_backend show_the_spinner -- --ignored --nocapture`
#[test]
#[ignore = "prints the generated source"]
fn show_the_spinner() {
    let out = compile_rust("Spinner", &spinner(), &registry());
    println!("{}", out.source.expect("source").source);
}
