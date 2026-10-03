//! The node registry: built-in, engine, module and graph nodes, the catalog, and checking an
//! asset's nodes and links.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use ackee_graph::{
    ComponentDesc, EventOp, FlowOp, GraphAsset, GraphContext, GraphKind, MathFn, NodeDef, NodeId,
    NodeKind, NodeOp, NodeRegistry, PinDir, PropertyLiteral, ResolveError, Section,
};
use ackee_reflect::{
    EnumDesc, EventDesc, FieldDesc, FunctionDesc, FunctionFlags, ParamDesc, PropertyValue, TypeDesc,
};
use ackee_scene::reflected::EngineComponents;

fn door_mode() -> Arc<EnumDesc> {
    Arc::new(EnumDesc {
        name: "DoorMode".into(),
        values: vec![("Swinging".into(), 0), ("Sliding".into(), 1)],
    })
}

fn node(key: &str) -> ackee_graph::Node {
    ackee_graph::Node::new(NodeId(1), key, [0.0, 0.0])
}

fn with(key: &str, settings: &[(&str, PropertyLiteral)]) -> ackee_graph::Node {
    let mut n = node(key);
    n.settings = settings
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    n
}

fn text(s: &str) -> PropertyLiteral {
    PropertyLiteral::Text(s.into())
}

fn function(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
) -> FunctionDesc {
    FunctionDesc {
        name: name.into(),
        flags,
        params: params
            .iter()
            .map(|(n, ty)| ParamDesc {
                name: (*n).into(),
                ty: ty.clone(),
            })
            .collect(),
        returns,
    }
}

/// The engine as a host would describe it: natives, the scene's engine components, a
/// keypad module component and the door's enum.
fn registry() -> NodeRegistry {
    let mut registry = NodeRegistry::with_builtins();
    registry.add_natives(&[
        function(
            "log",
            FunctionFlags::GRAPH_CALLABLE,
            &[("message", TypeDesc::String)],
            None,
        ),
        function(
            "find_entity",
            FunctionFlags::GRAPH_CALLABLE | FunctionFlags::PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Entity),
        ),
        function("secret", FunctionFlags::default(), &[], None),
    ]);
    registry.add_engine_components(&EngineComponents::with_scene_components());
    registry.add_enum("doors.DoorMode", door_mode());
    registry.add_component(ComponentDesc {
        name: "keypad_rust.Keypad".into(),
        fields: vec![FieldDesc::new("code", TypeDesc::String, 0)],
        read_only: Vec::new(),
        functions: vec![
            function(
                "CheckCode",
                FunctionFlags::GRAPH_CALLABLE,
                &[("Code", TypeDesc::String)],
                Some(TypeDesc::Bool),
            ),
            function("Internal", FunctionFlags::default(), &[], None),
        ],
        events: vec![EventDesc {
            name: "CodeAccepted".into(),
            params: vec![ParamDesc {
                name: "Code".into(),
                ty: TypeDesc::String,
            }],
        }],
    });
    registry
}

fn door() -> GraphAsset {
    GraphAsset::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/door.graph.ron"))
        .unwrap()
}

fn resolve_in(
    registry: &NodeRegistry,
    asset: &GraphAsset,
    section: Section,
    n: &ackee_graph::Node,
) -> Result<NodeDef, ResolveError> {
    registry.resolve(n, &GraphContext::new(asset, &section))
}

fn resolve(registry: &NodeRegistry, n: &ackee_graph::Node) -> Result<NodeDef, ResolveError> {
    resolve_in(
        registry,
        &door(),
        Section::EventGraph("EventGraph".into()),
        n,
    )
}

fn signature(registry: &NodeRegistry, n: &ackee_graph::Node) -> String {
    resolve(registry, n)
        .unwrap_or_else(|e| panic!("{}: {e}", n.key))
        .signature()
}

#[test]
fn built_in_nodes_have_the_expected_pins() {
    let registry = registry();
    for (key, expected) in [
        (
            "math.Add.f32",
            "math.Add.f32(A: f32, B: f32) -> (Result: f32)",
        ),
        (
            "math.Less.u64",
            "math.Less.u64(A: u64, B: u64) -> (Result: bool)",
        ),
        (
            "math.Cross.vec3",
            "math.Cross.vec3(A: vec3, B: vec3) -> (Result: vec3)",
        ),
        (
            "math.Scale.color",
            "math.Scale.color(Value: color, Scale: f32) -> (Result: color)",
        ),
        (
            "math.Break.vec2",
            "math.Break.vec2(Value: vec2) -> (X: f32, Y: f32)",
        ),
        (
            "math.Rotate.quat",
            "math.Rotate.quat(Rotation: quat, Vector: vec3) -> (Result: vec3)",
        ),
        (
            "math.Compose.mat4",
            "math.Compose.mat4(Translation: vec3, Rotation: quat, Scale: vec3) -> (Result: mat4)",
        ),
        (
            "math.Equal.enum",
            "math.Equal.enum(A: wildcard 0 enum, B: wildcard 0 enum) -> (Result: bool)",
        ),
        ("logic.Not", "logic.Not(Value: bool) -> (Result: bool)"),
        (
            "string.From.vec3",
            "string.From.vec3(Value: vec3) -> (Result: string)",
        ),
        (
            "convert.i32.f64",
            "convert.i32.f64(Value: i32) -> (Result: f64)",
        ),
        (
            "entity.IsValid",
            "entity.IsValid(Value: entity) -> (Result: bool)",
        ),
        (
            "flow.Branch",
            "flow.Branch(exec, Condition: bool) -> (True, False)",
        ),
        (
            "flow.ForEach",
            "flow.ForEach(exec, Array: array<wildcard 0>) -> (LoopBody, Element: wildcard 0, Index: i32, Completed)",
        ),
        (
            "flow.Gate",
            "flow.Gate(Enter, Open, Close, Toggle, StartClosed: bool) -> (Exit)",
        ),
        ("event.Tick", "event.Tick() -> (then, DeltaSeconds: f32)"),
        (
            "event.ContactForce",
            "event.ContactForce() -> (then, Other: entity, Magnitude: f32, Force: vec3)",
        ),
        (
            "latent.Delay",
            "latent.Delay(exec, Duration: f32) -> (then)",
        ),
        (
            "latent.Tween",
            "latent.Tween(exec, Duration: f32, From: wildcard 0 blendable, To: wildcard 0 blendable, Ease: Ease) -> (Update, Finished, Value: wildcard 0 blendable, Alpha: f32)",
        ),
    ] {
        assert_eq!(signature(&registry, &node(key)), expected);
    }

    let add = resolve(&registry, &node("math.Add.i32")).unwrap();
    assert_eq!(add.kind, NodeKind::Pure);
    assert!(
        matches!(&add.op, NodeOp::Math(op) if op.func == MathFn::Add && op.ty == TypeDesc::I32)
    );
    assert_eq!(add.pin("A").unwrap().default, Some(PropertyValue::I32(0)));
    let tick = resolve(&registry, &node("event.Tick")).unwrap();
    assert_eq!(tick.kind, NodeKind::Entry);
    assert_eq!(tick.op, NodeOp::Event(EventOp::Tick));
    let trigger = resolve(&registry, &node("event.TriggerEnter")).unwrap();
    assert_eq!(
        trigger.op,
        NodeOp::Event(EventOp::Component {
            component: "physics".into(),
            event: "TriggerEnter".into()
        })
    );
    // Unsigned integers can't be negated; strings have no Less.
    for key in [
        "math.Negate.u32",
        "math.Less.string",
        "math.Nope.f32",
        "nope",
        "flow.Nope",
    ] {
        assert_eq!(
            resolve(&registry, &node(key)),
            Err(ResolveError::Unknown),
            "{key}"
        );
    }
}

#[test]
fn parametric_nodes_follow_their_settings() {
    let registry = registry();
    let number = PropertyLiteral::Number;

    assert_eq!(
        signature(&registry, &node("flow.Sequence")),
        "flow.Sequence(exec) -> (then_0, then_1)"
    );
    assert_eq!(
        signature(
            &registry,
            &with("flow.Sequence", &[("outputs", number(3.0))])
        ),
        "flow.Sequence(exec) -> (then_0, then_1, then_2)"
    );
    for bad in [0.0, 17.0, -1.0] {
        assert!(matches!(
            resolve(
                &registry,
                &with("flow.Sequence", &[("outputs", number(bad))])
            ),
            Err(ResolveError::Invalid(_))
        ));
    }
    assert_eq!(
        signature(
            &registry,
            &with(
                "flow.SwitchInt",
                &[("cases", PropertyLiteral::Vector(vec![1.0, 5.0, -2.0]))]
            )
        ),
        "flow.SwitchInt(exec, Selection: i32) -> (1, 5, -2, Default)"
    );
    assert_eq!(
        resolve(
            &registry,
            &with(
                "flow.SwitchInt",
                &[("cases", PropertyLiteral::Vector(vec![1.0, 1.0]))]
            )
        ),
        Err(ResolveError::Invalid("the case `1` is listed twice".into()))
    );
    assert_eq!(
        signature(
            &registry,
            &with(
                "flow.SwitchString",
                &[(
                    "cases",
                    PropertyLiteral::List(vec![text("red"), text("green")])
                )]
            )
        ),
        "flow.SwitchString(exec, Selection: string) -> (red, green, Default)"
    );
    assert!(matches!(
        resolve(
            &registry,
            &with(
                "flow.SwitchString",
                &[("cases", PropertyLiteral::List(vec![text("Default")]))]
            )
        ),
        Err(ResolveError::Invalid(_))
    ));
    // Enums by short name, while only one module declares the name.
    let switch = resolve(&registry, &node("flow.SwitchEnum.DoorMode")).unwrap();
    assert_eq!(
        switch.signature(),
        "flow.SwitchEnum.DoorMode(exec, Selection: DoorMode) -> (Swinging, Sliding, Default)"
    );
    assert!(matches!(switch.op, NodeOp::Flow(FlowOp::SwitchEnum(_))));
    assert!(resolve(&registry, &node("flow.SwitchEnum.doors.DoorMode")).is_ok());
    let mut ambiguous = registry.clone();
    ambiguous.add_enum("windows.DoorMode", door_mode());
    assert_eq!(
        resolve(&ambiguous, &node("flow.SwitchEnum.DoorMode")),
        Err(ResolveError::Unknown)
    );
    assert!(resolve(&ambiguous, &node("flow.SwitchEnum.windows.DoorMode")).is_ok());

    assert_eq!(
        resolve(
            &registry,
            &with("flow.While", &[("max_iterations", number(50.0))])
        )
        .unwrap()
        .op,
        NodeOp::Flow(FlowOp::While { max_iterations: 50 })
    );
    assert_eq!(
        resolve(&registry, &node("flow.While")).unwrap().op,
        NodeOp::Flow(FlowOp::While {
            max_iterations: ackee_graph::registry::DEFAULT_MAX_ITERATIONS
        })
    );
    assert_eq!(
        signature(&registry, &with("flow.Select", &[("options", number(3.0))])),
        "flow.Select(Index: i32, Option_0: wildcard 0, Option_1: wildcard 0, Option_2: wildcard 0) -> (Result: wildcard 0)"
    );
    assert_eq!(
        signature(
            &registry,
            &with("flow.Reroute", &[("exec", PropertyLiteral::Bool(true))])
        ),
        "flow.Reroute(In) -> (Out)"
    );
    assert_eq!(
        signature(&registry, &node("flow.Reroute")),
        "flow.Reroute(In: wildcard 0) -> (Out: wildcard 0)"
    );

    assert_eq!(
        signature(
            &registry,
            &with("event.InputPressed", &[("action", text("Jump"))])
        ),
        "event.InputPressed() -> (then)"
    );
    assert_eq!(
        resolve(
            &registry,
            &with("event.InputReleased", &[("action", text("Fire"))])
        )
        .unwrap()
        .op,
        NodeOp::Event(EventOp::InputReleased("Fire".into()))
    );
    assert!(matches!(
        resolve(&registry, &node("event.InputPressed")),
        Err(ResolveError::Invalid(_))
    ));
    let param = |name: &str, ty: &str| {
        PropertyLiteral::Map(BTreeMap::from([
            ("name".to_owned(), text(name)),
            ("type".to_owned(), text(ty)),
        ]))
    };
    let custom = with(
        "event.Custom",
        &[
            ("name", text("Unlock")),
            (
                "params",
                PropertyLiteral::List(vec![param("mode", "DoorMode"), param("by", "entity")]),
            ),
        ],
    );
    assert_eq!(
        signature(&registry, &custom),
        "event.Custom() -> (then, mode: DoorMode, by: entity)"
    );
    for bad in [
        vec![("name", text("not a name"))],
        vec![
            ("name", text("Unlock")),
            ("params", PropertyLiteral::List(vec![param("x", "Nope")])),
        ],
        vec![
            ("name", text("Unlock")),
            (
                "params",
                PropertyLiteral::List(vec![param("x", "i32"), param("x", "i32")]),
            ),
        ],
    ] {
        assert!(matches!(
            resolve(&registry, &with("event.Custom", &bad)),
            Err(ResolveError::Invalid(_))
        ));
    }
}

#[test]
fn engine_functions_and_components_become_nodes() {
    let registry = registry();
    assert_eq!(
        signature(&registry, &node("native.log")),
        "native.log(exec, message: string) -> (then)"
    );
    let find = resolve(&registry, &node("native.find_entity")).unwrap();
    assert_eq!(find.kind, NodeKind::Pure);
    assert_eq!(
        find.signature(),
        "native.find_entity(name: string) -> (Result: entity)"
    );
    // Functions that aren't graph-callable don't become nodes.
    assert_eq!(
        resolve(&registry, &node("native.secret")),
        Err(ResolveError::Unknown)
    );

    assert_eq!(
        signature(&registry, &node("get.Transform.translation")),
        "get.Transform.translation(Target: entity) -> (Value: vec3)"
    );
    let set = resolve(&registry, &node("set.Transform.rotation")).unwrap();
    assert_eq!(
        set.signature(),
        "set.Transform.rotation(exec, Target: entity, Value: quat) -> (then, Value: quat)"
    );
    assert_eq!(
        set.pin("Target").unwrap().default,
        Some(PropertyValue::Entity(0))
    );
    assert_eq!(
        set.pin("Value").unwrap().default,
        Some(PropertyValue::Quat([0.0, 0.0, 0.0, 1.0]))
    );
    assert!(resolve(&registry, &node("get.Name.name")).is_ok());
    assert_eq!(
        resolve(&registry, &node("get.Transform.nope")),
        Err(ResolveError::Unknown)
    );

    let mut read_only = registry.clone();
    read_only.add_component(ComponentDesc {
        name: "Velocity".into(),
        fields: vec![FieldDesc::new("linear", TypeDesc::Vec3, 0)],
        read_only: vec!["linear".into()],
        ..ComponentDesc::default()
    });
    assert!(resolve(&read_only, &node("get.Velocity.linear")).is_ok());
    assert_eq!(
        resolve(&read_only, &node("set.Velocity.linear")),
        Err(ResolveError::Invalid(
            "`linear` of `Velocity` is read-only".into()
        ))
    );
}

#[test]
fn module_components_expose_fields_functions_and_events() {
    let registry = registry();
    let check = resolve(&registry, &node("call.Keypad.CheckCode")).unwrap();
    assert_eq!(
        check.signature(),
        "call.Keypad.CheckCode(exec, Target: entity, Code: string) -> (then, Result: bool)"
    );
    assert_eq!(
        check.op,
        NodeOp::CallComponent {
            component: "keypad_rust.Keypad".into(),
            function: "CheckCode".into()
        }
    );
    assert_eq!(
        resolve(&registry, &node("call.keypad_rust.Keypad.CheckCode"))
            .unwrap()
            .op,
        check.op
    );
    assert!(matches!(
        resolve(&registry, &node("call.Keypad.Internal")),
        Err(ResolveError::Invalid(_))
    ));
    assert_eq!(
        signature(&registry, &node("on.Keypad.CodeAccepted")),
        "on.Keypad.CodeAccepted() -> (then, Code: string)"
    );
    assert_eq!(
        signature(&registry, &node("set.Keypad.code")),
        "set.Keypad.code(exec, Target: entity, Value: string) -> (then, Value: string)"
    );
}

#[test]
fn a_graph_sees_its_own_variables_functions_locals_and_macros() {
    let registry = registry();
    let door = door();
    let event_graph = Section::EventGraph("EventGraph".into());
    let can_open = Section::Function("CanOpen".into());
    let in_graph = |key: &str| resolve_in(&registry, &door, event_graph.clone(), &node(key));
    let in_function = |key: &str| resolve_in(&registry, &door, can_open.clone(), &node(key));

    assert_eq!(
        in_graph("self.get.open_speed").unwrap().signature(),
        "self.get.open_speed() -> (Value: f32)"
    );
    assert_eq!(
        in_graph("self.set.mode").unwrap().signature(),
        "self.set.mode(exec, Value: DoorMode) -> (then, Value: DoorMode)"
    );
    assert_eq!(
        in_graph("self.get.sounds").unwrap().signature(),
        "self.get.sounds() -> (Value: array<asset>)"
    );
    let call = in_graph("self.call.CanOpen").unwrap();
    assert_eq!(call.kind, NodeKind::Pure);
    assert_eq!(
        call.signature(),
        "self.call.CanOpen(keys: i32) -> (allowed: bool)"
    );
    assert_eq!(
        in_graph("self.call.ServerOpen").unwrap().signature(),
        "self.call.ServerOpen(exec) -> (then)"
    );
    assert_eq!(
        in_graph("self.macro.OpenOnce").unwrap().signature(),
        "self.macro.OpenOnce(In, Target: wildcard 0) -> (Out)"
    );
    assert_eq!(in_graph("self.get.nope"), Err(ResolveError::Unknown));

    assert_eq!(
        in_function("function.Entry").unwrap().signature(),
        "function.Entry() -> (then, keys: i32)"
    );
    assert_eq!(
        in_function("function.Return").unwrap().signature(),
        "function.Return(exec, allowed: bool) -> ()"
    );
    assert_eq!(
        in_function("local.set.spare").unwrap().signature(),
        "local.set.spare(exec, Value: i32) -> (then, Value: i32)"
    );
    assert!(matches!(
        in_graph("function.Entry"),
        Err(ResolveError::Invalid(_))
    ));
    assert!(matches!(
        in_graph("local.get.spare"),
        Err(ResolveError::Invalid(_))
    ));
    assert!(matches!(
        in_graph("macro.Entry"),
        Err(ResolveError::Invalid(_))
    ));

    let open_once = Section::Macro("OpenOnce".into());
    assert_eq!(
        resolve_in(&registry, &door, open_once.clone(), &node("macro.Entry"))
            .unwrap()
            .signature(),
        "macro.Entry() -> (In, Target: wildcard 0)"
    );
    assert_eq!(
        resolve_in(&registry, &door, open_once.clone(), &node("macro.Exit"))
            .unwrap()
            .signature(),
        "macro.Exit(Out) -> ()"
    );
    assert!(matches!(
        resolve_in(&registry, &door, open_once, &node("self.macro.OpenOnce")),
        Err(ResolveError::Invalid(_))
    ));

    // A variable of an enum no loaded module declares.
    let bare = NodeRegistry::with_builtins();
    assert_eq!(
        resolve_in(&bare, &door, event_graph, &node("self.get.mode")),
        Err(ResolveError::Invalid(
            "no enum or struct is named `DoorMode`".into()
        ))
    );
}

#[test]
fn graph_assets_register_as_components_libraries_and_macros() {
    let mut registry = registry();
    registry.add_graph("doors.Door", &door());

    let mut library = GraphAsset::new(GraphKind::FunctionLibrary);
    library.functions.push(ackee_graph::Function {
        name: "Average".into(),
        inputs: vec![
            ackee_graph::Param::new("A", ackee_graph::TypeExpr::parse("f32").unwrap()),
            ackee_graph::Param::new("B", ackee_graph::TypeExpr::parse("f32").unwrap()),
        ],
        outputs: vec![
            ackee_graph::Param::new("Mean", ackee_graph::TypeExpr::parse("f32").unwrap()),
            ackee_graph::Param::new("Spread", ackee_graph::TypeExpr::parse("f32").unwrap()),
        ],
        flags: vec![ackee_graph::FunctionFlag::Pure],
        ..ackee_graph::Function::default()
    });
    registry.add_graph("MathUtils", &library);
    let mut macros = GraphAsset::new(GraphKind::MacroLibrary);
    macros.macros = door().macros;
    registry.add_graph("FlowUtils", &macros);

    assert_eq!(
        signature(&registry, &node("get.Door.mode")),
        "get.Door.mode(Target: entity) -> (Value: DoorMode)"
    );
    assert_eq!(
        signature(&registry, &node("call.Door.CanOpen")),
        "call.Door.CanOpen(Target: entity, keys: i32) -> (allowed: bool)"
    );
    assert_eq!(
        signature(&registry, &node("call.MathUtils.Average")),
        "call.MathUtils.Average(A: f32, B: f32) -> (Mean: f32, Spread: f32)"
    );
    assert_eq!(
        resolve(&registry, &node("call.MathUtils.Average"))
            .unwrap()
            .op,
        NodeOp::CallLibrary {
            library: "MathUtils".into(),
            function: "Average".into()
        }
    );
    assert_eq!(
        signature(&registry, &node("macro.FlowUtils.OpenOnce")),
        "macro.FlowUtils.OpenOnce(In, Target: wildcard 0) -> (Out)"
    );
}

#[test]
fn the_catalog_lists_what_can_be_placed_and_every_entry_resolves() {
    let registry = registry();
    let door = door();
    let section = Section::Function("CanOpen".into());
    let ctx = GraphContext::new(&door, &section);
    let catalog = registry.catalog(&ctx);
    let keys: Vec<&str> = catalog.iter().map(|e| e.key.as_str()).collect();
    for key in [
        "flow.Branch",
        "flow.SwitchInt",
        "flow.SwitchEnum.doors.DoorMode",
        "math.Add.f32",
        "native.log",
        "get.Transform.translation",
        "call.keypad_rust.Keypad.CheckCode",
        "on.keypad_rust.Keypad.CodeAccepted",
        "self.get.is_open",
        "self.call.OnIsOpen",
        "self.macro.OpenOnce",
        "local.get.spare",
        "function.Entry",
        "event.InputPressed",
    ] {
        assert!(keys.contains(&key), "{key} is missing");
    }
    // Not placeable here.
    for key in [
        "native.secret",
        "call.keypad_rust.Keypad.Internal",
        "macro.Entry",
    ] {
        assert!(!keys.contains(&key), "{key} is listed");
    }
    for entry in &catalog {
        let mut n = node(&entry.key);
        n.settings = entry.settings.clone();
        let def = registry.resolve(&n, &ctx).unwrap();
        assert_eq!(def.title, entry.title);
        assert!(!entry.category.is_empty());
    }
    assert!(catalog.len() > 300, "{} entries", catalog.len());
}

#[test]
fn every_built_in_node_is_well_formed() {
    let registry = NodeRegistry::with_builtins();
    let asset = GraphAsset::new(GraphKind::Component);
    let section = Section::EventGraph("EventGraph".into());
    let ctx = GraphContext::new(&asset, &section);
    for entry in registry.catalog(&ctx) {
        let mut n = node(&entry.key);
        n.settings = entry.settings;
        let def = registry.resolve(&n, &ctx).unwrap();
        let mut names = std::collections::BTreeSet::new();
        for pin in &def.pins {
            assert!(
                names.insert((pin.dir, pin.name.as_str())),
                "{}: two {:?} pins named {}",
                def.key,
                pin.dir,
                pin.name
            );
            if pin.dir == PinDir::Out {
                assert!(
                    pin.default.is_none(),
                    "{}: output {} has a default",
                    def.key,
                    pin.name
                );
            }
        }
        let has_exec = def.pins.iter().any(|p| p.kind.is_exec());
        match def.kind {
            NodeKind::Pure => assert!(!has_exec, "{} is pure with execution pins", def.key),
            NodeKind::Entry => assert!(
                def.inputs().next().is_none(),
                "{} is an entry with inputs",
                def.key
            ),
            NodeKind::Impure | NodeKind::Latent => {
                assert!(has_exec, "{} has no execution pins", def.key);
            }
        }
    }
}

const CHECKED: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "count", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "flow.Branch", pins: {"Condition": true}),
                (id: 3, key: "native.log", pins: {"message": "hello"}),
                (id: 4, key: "self.get.count"),
                (id: 5, key: "math.Greater.i32", pins: {"B": 3.0}),
                (id: 6, key: "flow.Sequence", settings: {"outputs": 2.0}),
                (id: 7, key: "latent.Delay", pins: {"Duration": 0.5}),
                (id: 8, key: "event.Custom", settings: {"name": "Ping"}),
                (id: 9, key: "self.call.Ping"),
                (id: 10, key: "self.call.Helper", pins: {"x": 2.0}),
            ],
            links: [
                (from: (1, "then"), to: (6, "exec")),
                (from: (6, "then_0"), to: (2, "exec")),
                (from: (6, "then_1"), to: (7, "exec")),
                (from: (4, "Value"), to: (5, "A")),
                (from: (5, "Result"), to: (2, "Condition")),
                (from: (2, "True"), to: (3, "exec")),
                (from: (7, "then"), to: (9, "exec")),
                (from: (8, "then"), to: (10, "exec")),
            ],
        ),
    ],
    functions: [
        (
            name: "Helper",
            inputs: [
                (name: "x", type: "i32"),
            ],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "self.set.count"),
                (id: 3, key: "function.Return"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "x"), to: (2, "Value")),
                (from: (2, "then"), to: (3, "exec")),
            ],
        ),
    ],
)"#;

fn check(text: &str) -> Vec<String> {
    let asset = GraphAsset::parse(text, Path::new("checked.graph.ron")).unwrap();
    assert_eq!(asset.validate(), []);
    asset
        .check_nodes(&registry())
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn a_sound_graph_checks_clean() {
    assert_eq!(check(CHECKED), Vec::<String>::new());
    // The door has one node from the future, and nothing else wrong.
    assert_eq!(
        door()
            .check_nodes(&registry())
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        [
            "warning: event graph `EventGraph`, node 7: unknown node `engine.Transform.SetLocalLocation`; it is kept but does nothing",
            "warning: event graph `EventGraph`, node 12: unknown node `future.Teleport`; it is kept but does nothing",
            "warning: function `OnIsOpen`, node 2: unknown node `sound.Play`; it is kept but does nothing",
        ]
    );
}

#[test]
fn broken_graphs_report_each_problem_where_it_is() {
    let broken = CHECKED
        .replace(
            r#"(id: 5, key: "math.Greater.i32", pins: {"B": 3.0}),"#,
            r#"(id: 5, key: "math.Greater.i32", pins: {"B": "three", "C": 1.0}),"#,
        )
        .replace(
            r#"(id: 6, key: "flow.Sequence", settings: {"outputs": 2.0}),"#,
            r#"(id: 6, key: "flow.Sequence", settings: {"outputs": 99.0}),
                (id: 11, key: "event.BeginPlay"),
                (id: 12, key: "sound.Play"),"#,
        )
        .replace(
            r#"(from: (5, "Result"), to: (2, "Condition")),"#,
            r#"(from: (5, "Result"), to: (2, "Condition")),
                (from: (4, "Value"), to: (2, "Condition")),
                (from: (2, "Condition"), to: (3, "message")),
                (from: (2, "True"), to: (3, "message")),
                (from: (2, "True"), to: (7, "exec")),
                (from: (12, "then"), to: (3, "exec")),
                (from: (3, "then"), to: (4, "Nope")),"#,
        )
        .replace(
            r#"(id: 3, key: "function.Return"),"#,
            r#"(id: 3, key: "function.Return"),
                (id: 4, key: "event.Tick"),
                (id: 5, key: "latent.NextTick"),
                (id: 6, key: "function.Entry"),"#,
        )
        .replace(
            r#"settings: {"name": "Ping"}"#,
            r#"settings: {"name": "Helper"}"#,
        );
    assert_eq!(
        check(&broken),
        [
            "error: event graph `EventGraph`, node 5, pin `B`: the value is not of type `i32`",
            "warning: event graph `EventGraph`, node 5, pin `C`: `Greater` has no input `C`; the value is ignored",
            "error: event graph `EventGraph`, node 6: the setting `outputs` must be 1 to 16",
            "warning: event graph `EventGraph`, node 9: unknown node `self.call.Ping`; it is kept but does nothing",
            "error: event graph `EventGraph`, node 11: BeginPlay is already handled (event graph `EventGraph`, node 1)",
            "warning: event graph `EventGraph`, node 12: unknown node `sound.Play`; it is kept but does nothing",
            "error: event graph `EventGraph`, node 2, pin `Condition`: a link starts at an input pin",
            "error: event graph `EventGraph`, node 3, pin `message`: a link joins an execution pin to a value pin",
            "error: event graph `EventGraph`, node 2, pin `True`: an execution output leads to one place (use a Sequence)",
            "error: event graph `EventGraph`, node 4, pin `Nope`: `Get count` has no pin `Nope`",
            "error: event graph `EventGraph`, node 2, pin `Condition`: a value input takes one link",
            "error: function `Helper`, node 4: events belong in event graphs",
            "error: function `Helper`, node 5: functions run to completion: latent nodes belong in event graphs",
            "error: function `Helper`: there is more than one entry node",
            "error: function `Helper`: a custom event is also named `Helper`",
        ]
    );
}

#[test]
fn libraries_and_pure_functions_are_restricted() {
    let library = r#"(
        version: 1,
        kind: FunctionLibrary,
        functions: [
            (
                name: "Twice",
                flags: [pure],
                nodes: [
                    (id: 1, key: "function.Entry"),
                    (id: 2, key: "native.log"),
                    (id: 3, key: "self.get.count"),
                    (id: 4, key: "math.Add.i32"),
                    (id: 5, key: "flow.Branch"),
                    (id: 6, key: "self.call.Half"),
                ],
            ),
            (
                name: "Half",
                flags: [pure],
            ),
        ],
    )"#;
    assert_eq!(
        check(library),
        [
            "error: function `Twice`, node 2: a pure function calls only pure nodes",
            "warning: function `Twice`, node 3: unknown node `self.get.count`; it is kept but does nothing",
        ]
    );
}
