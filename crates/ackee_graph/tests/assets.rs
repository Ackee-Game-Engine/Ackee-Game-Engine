//! Reading, writing and checking `*.graph.ron` files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_graph::{
    FunctionFlag, GRAPH_VERSION, GraphAsset, GraphBody, GraphError, GraphKind, NodeId, PinRef,
    PinType, PropertyLiteral, TypeExpr, VariableFlag,
};
use ackee_reflect::{EnumDesc, FieldFlags, PropertyValue, TypeDesc};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn load(name: &str) -> GraphAsset {
    GraphAsset::load(&data(name)).unwrap_or_else(|e| panic!("{e}"))
}

fn door_mode() -> TypeDesc {
    TypeDesc::Enum(Arc::new(EnumDesc {
        name: "DoorMode".into(),
        values: vec![("Swinging".into(), 0), ("Sliding".into(), 1)],
    }))
}

#[test]
fn a_hand_written_asset_loads_in_canonical_order() {
    let door = load("door_unsorted.graph.ron");
    assert_eq!(door.version, GRAPH_VERSION);
    assert_eq!(door.kind, GraphKind::Component);

    // Variables keep their order; flags are sorted without repeats.
    let names: Vec<&str> = door.variables.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "open_speed",
            "is_open",
            "keys_needed",
            "offset",
            "sounds",
            "mode"
        ]
    );
    let is_open = door.variable("is_open").unwrap();
    assert_eq!(
        is_open.flags,
        [VariableFlag::Replicated, VariableFlag::SaveGame]
    );
    assert_eq!(is_open.notify.as_deref(), Some("OnIsOpen"));

    // Nodes and comments by id, links by their ends without repeats.
    let graph = door.event_graph("EventGraph").unwrap();
    let ids: Vec<u32> = graph.nodes.iter().map(|n| n.id.0).collect();
    assert_eq!(ids, [1, 3, 4, 7, 12]);
    assert_eq!(graph.links.len(), 3);
    assert_eq!(graph.links[0].from, PinRef::new(NodeId(1), "then"));
    assert_eq!(graph.links_to(NodeId(3), "Condition").count(), 1);
    assert_eq!(graph.next_id(), NodeId(21));
    assert_eq!(
        graph.node(NodeId(1)).unwrap().comment.as_deref(),
        Some("Players only")
    );
    assert_eq!(
        graph.node(NodeId(4)).unwrap().pins["B"],
        PropertyLiteral::Number(1.0)
    );

    let can_open = door.function("CanOpen").unwrap();
    assert_eq!(can_open.flags, [FunctionFlag::Pure]);
    assert_eq!(can_open.inputs[0].ty, PinType::parse("i32").unwrap());
    assert_eq!(can_open.locals[0].name, "spare");
    assert_eq!(
        door.function("ServerOpen").unwrap().flags,
        [FunctionFlag::RpcServer, FunctionFlag::Reliable]
    );
    let macro_def = door.macro_def("OpenOnce").unwrap();
    assert_eq!(macro_def.inputs[1].ty, PinType::Wildcard);

    assert_eq!(
        door.node_keys(),
        [
            "engine.Transform.SetLocalLocation",
            "event.TriggerEnter",
            "flow.Branch",
            "flow.DoOnce",
            "function.Entry",
            "function.Return",
            "future.Teleport",
            "math.GreaterEqual.i32",
            "sound.Play",
        ]
    );
    assert_eq!(door.validate(), []);
}

#[test]
fn assets_are_written_canonically_and_round_trip() {
    let door = load("door_unsorted.graph.ron");
    let text = door.to_ron();
    let canonical_path = data("door.graph.ron");
    if std::env::var_os("ACKEE_BLESS").is_some() {
        std::fs::write(&canonical_path, &text).unwrap();
    }
    let canonical = std::fs::read_to_string(&canonical_path)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        text, canonical,
        "the canonical form changed; rerun with ACKEE_BLESS=1 if that is intended"
    );

    // Writing what was read changes nothing, and reading what was written gives the asset.
    let reread = GraphAsset::parse(&text, &canonical_path).unwrap();
    assert_eq!(reread, door);
    assert_eq!(reread.to_ron(), text);
    // The layout writer covers every field serde knows (the door sets them all).
    let plain = ron::ser::to_string(&door).unwrap();
    assert_eq!(GraphAsset::parse(&plain, &canonical_path).unwrap(), reread);

    // One node per line: moving a node changes one line.
    let mut moved = door.clone();
    moved.event_graphs[0].node_mut(NodeId(3)).unwrap().pos = [330.0, 90.0];
    let moved_text = moved.to_ron();
    let changed = text
        .lines()
        .zip(moved_text.lines())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(text.lines().count(), moved_text.lines().count());
    assert_eq!(changed, 1);

    // Saving writes the same text.
    let dir = std::env::temp_dir().join(format!("ackee_graph_assets_{}", std::process::id()));
    let path = dir.join("nested/door.graph.ron");
    door.save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nodes_with_unknown_keys_are_kept_with_a_warning() {
    let door = load("door.graph.ron");
    let known = |key: &str| !key.starts_with("future.");
    let warnings = door.unknown_keys(&known);
    assert_eq!(warnings.len(), 1);
    assert!(!warnings[0].is_error());
    assert_eq!(
        warnings[0].to_string(),
        "warning: event graph `EventGraph`, node 12: unknown node `future.Teleport`; it is kept but does nothing"
    );

    // Its pins and settings survive a save and load untouched.
    let reread = GraphAsset::parse(&door.to_ron(), Path::new("door.graph.ron")).unwrap();
    let teleport = reread.event_graphs[0].node(NodeId(12)).unwrap();
    assert_eq!(teleport.key, "future.Teleport");
    assert_eq!(
        teleport.pins["Where"],
        PropertyLiteral::Vector(vec![1.0, 2.0, 3.0])
    );
    assert_eq!(teleport.pins["Fast"], PropertyLiteral::Bool(true));
    assert_eq!(
        teleport.settings["mode"],
        PropertyLiteral::Text("blink".into())
    );
}

#[test]
fn variables_resolve_to_reflected_fields_with_defaults() {
    let door = load("door.graph.ron");
    let named = |name: &str| (name == "DoorMode").then(door_mode);
    let fields: Vec<_> = door
        .variables
        .iter()
        .map(|v| v.field(&named).unwrap())
        .collect();
    let types: Vec<String> = fields.iter().map(|f| f.ty.display_name()).collect();
    assert_eq!(
        types,
        ["f32", "bool", "i32", "vec3", "array<asset>", "DoorMode"]
    );
    assert!(
        fields[1]
            .meta
            .flags
            .contains(FieldFlags::REPLICATED | FieldFlags::REP_NOTIFY | FieldFlags::SAVE_GAME)
    );
    assert_eq!(fields[0].meta.range, Some((0.1, 10.0)));
    assert_eq!(fields[2].meta.category.as_deref(), Some("Rules"));
    assert_eq!(fields[5].meta.quantization.unwrap().bits, 3);

    let defaults: Vec<PropertyValue> = door
        .variables
        .iter()
        .zip(&fields)
        .map(|(v, f)| v.default_value(&f.ty).unwrap())
        .collect();
    assert_eq!(
        defaults,
        [
            PropertyValue::F32(2.5),
            PropertyValue::Bool(false),
            PropertyValue::I32(1),
            PropertyValue::Vec3([0.0, 3.0, 0.0]),
            PropertyValue::Array(vec![
                PropertyValue::Asset("sounds/open.wav".into()),
                PropertyValue::Asset("sounds/close.wav".into()),
            ]),
            PropertyValue::Enum(1),
        ]
    );

    // Without the module that declares DoorMode, that variable doesn't resolve.
    let err = door.variables[5].field(&|_| None).unwrap_err();
    assert_eq!(err.to_string(), "no enum or struct is named `DoorMode`");
    assert_eq!(
        TypeExpr::from_desc(&fields[4].ty),
        TypeExpr::parse("array<asset>").unwrap()
    );
}

#[test]
fn newer_broken_and_unversioned_files_are_refused() {
    let path = Path::new("x.graph.ron");
    match GraphAsset::parse("(version: 2, kind: Component, shiny_new_field: 3)", path) {
        Err(GraphError::Version { found: 2, .. }) => {}
        other => panic!("expected a version error, got {other:?}"),
    }
    let err = GraphAsset::parse("(version: 2)", path).unwrap_err();
    assert_eq!(
        err.to_string(),
        "graph file `x.graph.ron` has version 2; this build reads version 1"
    );
    assert!(matches!(
        GraphAsset::parse("(kind: Component)", path),
        Err(GraphError::Parse { message, .. }) if message == "missing `version`"
    ));
    // A field this version doesn't have is an error, not silently dropped data.
    assert!(matches!(
        GraphAsset::parse("(version: 1, colour: 3)", path),
        Err(GraphError::Parse { .. })
    ));
    assert!(matches!(
        GraphAsset::parse(
            r#"(version: 1, variables: [(name: "x", type: "array<")])"#,
            path
        ),
        Err(GraphError::Parse { message, .. }) if message.contains("`array<` is not a type")
    ));
    assert!(matches!(
        GraphAsset::parse("(version: 1", path),
        Err(GraphError::Parse { .. })
    ));
    assert!(matches!(
        GraphAsset::load(Path::new("does/not/exist.graph.ron")),
        Err(GraphError::Io { .. })
    ));

    // The smallest asset.
    let empty = GraphAsset::parse("(version: 1)", path).unwrap();
    assert_eq!(empty, GraphAsset::new(GraphKind::Component));
    assert_eq!(GraphAsset::parse(&empty.to_ron(), path).unwrap(), empty);
}

#[test]
fn a_new_asset_can_be_built_edited_and_saved() {
    use ackee_graph::{EventGraph, Link, Node, Variable};

    let mut asset = GraphAsset::new(GraphKind::Component);
    let mut score = Variable::new("score", TypeExpr::parse("i32").unwrap());
    score.flags.push(VariableFlag::Replicated);
    asset.variables.push(score);
    let mut graph = EventGraph {
        name: "EventGraph".into(),
        ..EventGraph::default()
    };
    let begin = graph.next_id();
    graph
        .nodes
        .push(Node::new(begin, "event.BeginPlay", [0.0, 0.0]));
    let print = graph.next_id();
    let mut node = Node::new(print, "engine.Log", [240.0, 0.0]);
    node.pins
        .insert("Message".into(), PropertyLiteral::Text("hello".into()));
    graph.nodes.push(node);
    graph.links.push(Link::new(
        PinRef::new(begin, "then"),
        PinRef::new(print, "exec"),
    ));
    asset.event_graphs.push(graph);
    assert_eq!(asset.validate(), []);

    let text = asset.to_ron();
    let reread = GraphAsset::parse(&text, Path::new("score.graph.ron")).unwrap();
    assert_eq!(reread, asset);
    let graph = &reread.event_graphs[0];
    assert_eq!(
        graph.node(NodeId(2)).unwrap().pins["Message"],
        PropertyLiteral::Text("hello".into())
    );
    assert_eq!(
        reread.variables[0].field(&|_| None).unwrap().meta.flags,
        FieldFlags::REPLICATED
    );
}
