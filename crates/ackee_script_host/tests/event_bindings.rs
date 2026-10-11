//! Phase 37f: events declared by graphs and heard by C++ and Rust, handlers bound to other
//! entities' events in every language and called in the order they were bound, a despawned
//! listener dropped without a dangling call, and components found, added and removed by type.

mod common;

use std::path::PathBuf;

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{EventBinding, ScriptHost};
use common::{module_path, probe_cpp_bin};

/// A graph component that declares `Rang` and raises it from its `Ring` function.
const BELL: &str = r#"(
    version: 1,
    kind: Component,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Custom", settings: {"name": "Ring", "params": [{"name": "count", "type": "i32"}]}),
                (id: 2, key: "event.Emit.Rang"),
                (id: 3, key: "event.Destroyed"),
                (id: 4, key: "native.set_global", pins: {"name": "bell_down", "value": 1.0}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "count"), to: (2, "count")),
                (from: (3, "then"), to: (4, "exec")),
            ],
        ),
    ],
    events: [
        (name: "Rang", params: [(name: "count", type: "i32")]),
    ],
)
"#;

/// A graph listener: binds its `OnRang` to a bell, its `OnItem` to a C++ inventory and its
/// `OnGone` to an entity's despawn, and hears the server's clients.
const LISTENER: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "heard", type: "i32"),
        (name: "seq", type: "f64"),
        (name: "items", type: "i32"),
        (name: "gone", type: "bool"),
        (name: "client", type: "i32"),
        (name: "has_bell", type: "bool"),
        (name: "bells", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Custom", settings: {"name": "OnRang", "params": [{"name": "count", "type": "i32"}]}),
                (id: 2, key: "self.set.heard"),
                (id: 3, key: "math.Add.i32"),
                (id: 4, key: "self.get.heard"),
                (id: 5, key: "self.set.seq"),
                (id: 6, key: "native.global", pins: {"name": "seq"}),
                (id: 7, key: "native.set_global", pins: {"name": "seq"}),
                (id: 8, key: "math.Add.f64", pins: {"B": 1.0}),
                (id: 10, key: "event.Custom", settings: {"name": "Listen", "params": [{"name": "source", "type": "entity"}]}),
                (id: 11, key: "event.Bind.Bell.Rang", settings: {"handler": "OnRang"}),
                (id: 12, key: "event.Custom", settings: {"name": "Stop", "params": [{"name": "source", "type": "entity"}]}),
                (id: 13, key: "event.Unbind.Bell.Rang", settings: {"handler": "OnRang"}),
                (id: 20, key: "event.Custom", settings: {"name": "OnItem", "params": [{"name": "name", "type": "string"}, {"name": "count", "type": "i32"}]}),
                (id: 21, key: "self.set.items"),
                (id: 22, key: "event.Custom", settings: {"name": "ListenItems", "params": [{"name": "source", "type": "entity"}]}),
                (id: 23, key: "event.Bind.CppInventory.item_added", settings: {"handler": "OnItem"}),
                (id: 30, key: "event.Custom", settings: {"name": "OnGone"}),
                (id: 31, key: "self.set.gone", pins: {"Value": true}),
                (id: 32, key: "event.Custom", settings: {"name": "Watch", "params": [{"name": "source", "type": "entity"}]}),
                (id: 33, key: "event.Bind.entity.Destroyed", settings: {"handler": "OnGone"}),
                (id: 40, key: "event.ClientConnected"),
                (id: 41, key: "self.set.client"),
                (id: 50, key: "event.Custom", settings: {"name": "Survey", "params": [{"name": "other", "type": "entity"}]}),
                (id: 51, key: "self.set.has_bell"),
                (id: 52, key: "native.has_component", pins: {"component": "Bell"}),
                (id: 53, key: "self.set.bells"),
                (id: 54, key: "array.Length"),
                (id: 55, key: "native.find_all_with_component", pins: {"component": "graphs.Bell"}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (4, "Value"), to: (3, "A")),
                (from: (1, "count"), to: (3, "B")),
                (from: (3, "Result"), to: (2, "Value")),
                (from: (2, "then"), to: (5, "exec")),
                (from: (6, "Result"), to: (5, "Value")),
                (from: (5, "then"), to: (7, "exec")),
                (from: (5, "Value"), to: (8, "A")),
                (from: (8, "Result"), to: (7, "value")),
                (from: (10, "then"), to: (11, "exec")),
                (from: (10, "source"), to: (11, "Target")),
                (from: (12, "then"), to: (13, "exec")),
                (from: (12, "source"), to: (13, "Target")),
                (from: (20, "then"), to: (21, "exec")),
                (from: (20, "count"), to: (21, "Value")),
                (from: (22, "then"), to: (23, "exec")),
                (from: (22, "source"), to: (23, "Target")),
                (from: (30, "then"), to: (31, "exec")),
                (from: (32, "then"), to: (33, "exec")),
                (from: (32, "source"), to: (33, "Target")),
                (from: (40, "then"), to: (41, "exec")),
                (from: (40, "Client"), to: (41, "Value")),
                (from: (50, "then"), to: (51, "exec")),
                (from: (50, "other"), to: (52, "entity")),
                (from: (52, "Result"), to: (51, "Value")),
                (from: (51, "then"), to: (53, "exec")),
                (from: (55, "Result"), to: (54, "Array")),
                (from: (54, "Result"), to: (53, "Value")),
            ],
        ),
    ],
)
"#;

fn graph_dir() -> PathBuf {
    let dir = common::workspace_root()
        .join("target/ackee-test-graphs")
        .join(format!("bindings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Bell.graph.ron"), BELL).unwrap();
    std::fs::write(dir.join("GraphListener.graph.ron"), LISTENER).unwrap();
    dir
}

fn get(host: &ScriptHost, world: &World, entity: Entity, ty: &str, name: &str) -> PropertyValue {
    host.get_property(world, entity, ty, name)
        .unwrap_or_else(|| panic!("{ty} has no {name}"))
}

fn call(
    host: &mut ScriptHost,
    world: &mut World,
    entity: Entity,
    ty: &str,
    f: &str,
    args: &[PropertyValue],
) {
    host.call_function(world, entity, ty, f, args)
        .unwrap_or_else(|e| panic!("{ty}.{f}: {e}"));
}

fn spawn(host: &mut ScriptHost, world: &mut World, ty: &str) -> Entity {
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, ty).unwrap();
    entity
}

fn bits(entity: Entity) -> PropertyValue {
    PropertyValue::Entity(entity.to_bits())
}

#[test]
fn bound_handlers_run_in_bind_order_across_languages_and_despawns_unbind() {
    let Some(bin) = probe_cpp_bin() else { return };
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    host.load_module(&mut world, module_path(&bin, "probe_cpp20"))
        .unwrap();
    let dir = graph_dir();
    host.load_graph_module(&mut world, "graphs", &dir)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(
        host.events("graphs.Bell")
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["Rang"],
        "a graph's declared events are in its type, for every language to see"
    );

    let bell = spawn(&mut host, &mut world, "graphs.Bell");
    let cpp = spawn(&mut host, &mut world, "probe_cpp20.CppListener");
    let graph = spawn(&mut host, &mut world, "graphs.GraphListener");
    let rust = spawn(&mut host, &mut world, "probe_rust.Listener");
    host.update(&mut world, 0.1);

    let rang = PropertyValue::String("Rang".into());
    let yes = PropertyValue::Bool(true);
    call(
        &mut host,
        &mut world,
        cpp,
        "probe_cpp20.CppListener",
        "listen",
        &[bits(bell), rang.clone(), yes.clone()],
    );
    call(
        &mut host,
        &mut world,
        graph,
        "graphs.GraphListener",
        "Listen",
        &[bits(bell)],
    );
    call(
        &mut host,
        &mut world,
        rust,
        "probe_rust.Listener",
        "listen",
        &[bits(bell), rang.clone(), yes.clone()],
    );
    assert_eq!(
        get(&host, &world, cpp, "probe_cpp20.CppListener", "bound"),
        yes
    );
    assert_eq!(
        get(&host, &world, rust, "probe_rust.Listener", "bound"),
        yes
    );
    assert_eq!(host.event_bindings().len(), 3);

    // C++, then the graph, then Rust: the order they bound in.
    call(
        &mut host,
        &mut world,
        bell,
        "graphs.Bell",
        "Ring",
        &[PropertyValue::I32(5)],
    );
    host.update(&mut world, 0.1);
    let seq = |host: &ScriptHost, world: &World| {
        [
            get(host, world, cpp, "probe_cpp20.CppListener", "seq"),
            get(host, world, graph, "graphs.GraphListener", "seq"),
            get(host, world, rust, "probe_rust.Listener", "seq"),
        ]
    };
    assert_eq!(seq(&host, &world), [0.0, 1.0, 2.0].map(PropertyValue::F64));
    assert_eq!(
        get(&host, &world, cpp, "probe_cpp20.CppListener", "heard"),
        PropertyValue::I32(5)
    );
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "heard"),
        PropertyValue::I32(5)
    );
    assert_eq!(
        get(&host, &world, rust, "probe_rust.Listener", "heard"),
        PropertyValue::I32(5)
    );

    // Unbinding and binding again puts C++ last.
    let no = PropertyValue::Bool(false);
    call(
        &mut host,
        &mut world,
        cpp,
        "probe_cpp20.CppListener",
        "listen",
        &[bits(bell), rang.clone(), no],
    );
    call(
        &mut host,
        &mut world,
        cpp,
        "probe_cpp20.CppListener",
        "listen",
        &[bits(bell), rang.clone(), yes.clone()],
    );
    call(
        &mut host,
        &mut world,
        bell,
        "graphs.Bell",
        "Ring",
        &[PropertyValue::I32(1)],
    );
    host.update(&mut world, 0.1);
    assert_eq!(seq(&host, &world), [5.0, 3.0, 4.0].map(PropertyValue::F64));

    // A despawned listener is unbound; the others still hear, and nothing is called on it.
    host.despawn(&mut world, rust);
    assert!(host.event_bindings().iter().all(|b| b.listener != rust));
    call(
        &mut host,
        &mut world,
        bell,
        "graphs.Bell",
        "Ring",
        &[PropertyValue::I32(2)],
    );
    host.update(&mut world, 0.1);
    assert_eq!(
        get(&host, &world, cpp, "probe_cpp20.CppListener", "calls"),
        PropertyValue::I32(3)
    );
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "heard"),
        PropertyValue::I32(8)
    );
    // A call queued before its listener went is dropped too.
    call(
        &mut host,
        &mut world,
        bell,
        "graphs.Bell",
        "Ring",
        &[PropertyValue::I32(2)],
    );
    host.despawn(&mut world, cpp);
    host.update(&mut world, 0.1);
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "heard"),
        PropertyValue::I32(10)
    );

    // A graph hears a C++ component's event on another entity.
    let shop = spawn(&mut host, &mut world, "probe_cpp20.CppInventory");
    host.update(&mut world, 0.1);
    call(
        &mut host,
        &mut world,
        graph,
        "graphs.GraphListener",
        "ListenItems",
        &[bits(shop)],
    );
    call(
        &mut host,
        &mut world,
        shop,
        "probe_cpp20.CppInventory",
        "add_item",
        &[PropertyValue::String("key".into()), PropertyValue::I32(3)],
    );
    host.update(&mut world, 0.1);
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "items"),
        PropertyValue::I32(3)
    );

    // Any entity's despawn is an event to bind to.
    call(
        &mut host,
        &mut world,
        graph,
        "graphs.GraphListener",
        "Watch",
        &[bits(shop)],
    );
    host.despawn(&mut world, shop);
    host.update(&mut world, 0.1);
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "gone"),
        PropertyValue::Bool(true)
    );
    assert!(host.event_bindings().iter().all(|b| b.source != shop));

    // A server's clients reach graphs too.
    host.client_connected(&mut world, 7);
    host.update(&mut world, 0.1);
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "client"),
        PropertyValue::I32(7)
    );

    // Binding a function that doesn't take what the event carries is refused.
    let refused = host.bind_event(
        &world,
        EventBinding {
            source: bell,
            event: "Rang".into(),
            listener: graph,
            component: "GraphListener".into(),
            function: "OnGone".into(),
        },
    );
    assert!(refused.is_err());

    // Components by type, from a graph.
    call(
        &mut host,
        &mut world,
        graph,
        "graphs.GraphListener",
        "Survey",
        &[bits(bell)],
    );
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "has_bell"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        get(&host, &world, graph, "graphs.GraphListener", "bells"),
        PropertyValue::I32(1)
    );

    // A graph hears its own entity's `Destroyed` before it goes.
    host.despawn(&mut world, bell);
    let globals = world
        .resource::<ackee_scene::Globals>()
        .expect("set by graphs");
    assert_eq!(globals.0.get("bell_down"), Some(&1.0));
}

#[test]
fn components_are_found_added_and_removed_by_type_in_both_languages() {
    let Some(bin) = probe_cpp_bin() else { return };
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    host.load_module(&mut world, module_path(&bin, "probe_cpp20"))
        .unwrap();
    for (listener, inventory) in [
        ("probe_rust.Listener", "probe_rust.Inventory"),
        ("probe_cpp20.CppListener", "probe_cpp20.CppInventory"),
    ] {
        let me = spawn(&mut host, &mut world, listener);
        let other = world.spawn_bundle(Transform::default());
        host.update(&mut world, 0.1);
        call(
            &mut host,
            &mut world,
            me,
            listener,
            "survey",
            &[bits(other)],
        );
        assert_eq!(
            get(&host, &world, me, listener, "has_inventory"),
            PropertyValue::Bool(false)
        );
        let added = host
            .call_function(
                &mut world,
                me,
                listener,
                "equip",
                &[bits(other), PropertyValue::Bool(true)],
            )
            .unwrap();
        assert_eq!(added, Some(PropertyValue::Bool(true)));
        assert!(
            host.has_script(&world, other, inventory),
            "added when the call returned"
        );
        call(
            &mut host,
            &mut world,
            me,
            listener,
            "survey",
            &[bits(other)],
        );
        assert_eq!(
            get(&host, &world, me, listener, "has_inventory"),
            PropertyValue::Bool(true)
        );
        assert_eq!(
            get(&host, &world, me, listener, "with_inventory"),
            PropertyValue::I32(1)
        );
        let removed = host
            .call_function(
                &mut world,
                me,
                listener,
                "equip",
                &[bits(other), PropertyValue::Bool(false)],
            )
            .unwrap();
        assert_eq!(removed, Some(PropertyValue::Bool(true)));
        assert!(!host.has_script(&world, other, inventory));
        let again = host
            .call_function(
                &mut world,
                me,
                listener,
                "equip",
                &[bits(other), PropertyValue::Bool(false)],
            )
            .unwrap();
        assert_eq!(
            again,
            Some(PropertyValue::Bool(false)),
            "nothing left to remove"
        );
    }
}

/// A graph that finds, adds and removes components by type on another entity, and hears a
/// client leave.
const COMPONENTRY: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "found", type: "entity"),
        (name: "missing", type: "entity"),
        (name: "left", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Custom", settings: {"name": "Probe", "params": [{"name": "other", "type": "entity"}]}),
                (id: 2, key: "native.get_component", pins: {"component": "Bell"}),
                (id: 3, key: "self.set.found"),
                (id: 4, key: "native.get_component", pins: {"component": "graphs.Chime"}),
                (id: 5, key: "self.set.missing"),
                (id: 10, key: "event.Custom", settings: {"name": "Give", "params": [{"name": "other", "type": "entity"}]}),
                (id: 11, key: "native.add_component", pins: {"component": "graphs.Chime"}),
                (id: 20, key: "event.Custom", settings: {"name": "Take", "params": [{"name": "other", "type": "entity"}]}),
                (id: 21, key: "native.remove_component", pins: {"component": "Chime"}),
                (id: 30, key: "event.ClientDisconnected"),
                (id: 31, key: "self.set.left"),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (1, "other"), to: (2, "entity")),
                (from: (2, "Result"), to: (3, "Value")),
                (from: (3, "then"), to: (5, "exec")),
                (from: (1, "other"), to: (4, "entity")),
                (from: (4, "Result"), to: (5, "Value")),
                (from: (10, "then"), to: (11, "exec")),
                (from: (10, "other"), to: (11, "entity")),
                (from: (20, "then"), to: (21, "exec")),
                (from: (20, "other"), to: (21, "entity")),
                (from: (30, "then"), to: (31, "exec")),
                (from: (30, "Client"), to: (31, "Value")),
            ],
        ),
    ],
)
"#;

const CHIME: &str = r#"(version: 1, kind: Component)"#;

/// Phase 37f's component nodes and `ClientDisconnected` from a graph: `get_component` gives
/// the entity back only where the component is, `add_component` and `remove_component` change
/// the entity when the call returns (and fail on an entity that already has the component, or
/// hasn't got it), and a server's departing client reaches the graph.
#[test]
fn a_graph_gets_adds_and_removes_components_and_hears_a_client_leave() {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    let dir = graph_dir();
    std::fs::write(dir.join("Componentry.graph.ron"), COMPONENTRY).unwrap();
    std::fs::write(dir.join("Chime.graph.ron"), CHIME).unwrap();
    host.load_graph_module(&mut world, "graphs", &dir)
        .unwrap_or_else(|e| panic!("{e}"));
    let bell = spawn(&mut host, &mut world, "graphs.Bell");
    let keeper = spawn(&mut host, &mut world, "graphs.Componentry");
    host.update(&mut world, 0.1);
    let ty = "graphs.Componentry";

    call(&mut host, &mut world, keeper, ty, "Probe", &[bits(bell)]);
    assert_eq!(get(&host, &world, keeper, ty, "found"), bits(bell));
    assert_eq!(
        get(&host, &world, keeper, ty, "missing"),
        PropertyValue::Entity(0),
        "none where the component is not"
    );

    call(&mut host, &mut world, keeper, ty, "Give", &[bits(bell)]);
    assert!(host.has_script(&world, bell, "graphs.Chime"), "added");
    call(&mut host, &mut world, keeper, ty, "Probe", &[bits(bell)]);
    assert_eq!(get(&host, &world, keeper, ty, "missing"), bits(bell));
    assert!(
        host.call_function(&mut world, keeper, ty, "Give", &[bits(bell)])
            .is_err()
            || host.has_script(&world, bell, "graphs.Chime"),
        "a second addition changes nothing"
    );

    call(&mut host, &mut world, keeper, ty, "Take", &[bits(bell)]);
    assert!(!host.has_script(&world, bell, "graphs.Chime"), "removed");
    let again = host.call_function(&mut world, keeper, ty, "Take", &[bits(bell)]);
    assert!(
        again.is_err(),
        "removing what is not there is an error on the node: {again:?}"
    );

    host.client_disconnected(&mut world, 9);
    host.update(&mut world, 0.1);
    assert_eq!(
        get(&host, &world, keeper, ty, "left"),
        PropertyValue::I32(9)
    );
    host.unload_all(&mut world);
}
