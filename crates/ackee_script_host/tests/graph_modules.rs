//! Graph modules beside a real Rust module (`test_modules/probe_rust`): loading, lifecycle,
//! properties, calls in both directions, events, networking notifications, runtime errors
//! and hot reload.

mod common;

use std::path::{Path, PathBuf};

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::{Globals, Transform};
use ackee_script_host::{Language, ScriptError, ScriptHost};

const INVENTORY: &str = "probe_rust.Inventory";
const COUNTER: &str = "graphs.Counter";
const DOOR: &str = "graphs.Door";

const COUNTER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "ticks", type: "i32"),
        (name: "speed", type: "f32", default: Some(2.0)),
        (name: "label", type: "string", default: Some("idle")),
        (name: "last_item", type: "string"),
        (name: "last_count", type: "i32"),
        (name: "health", type: "i32", flags: [replicated], notify: Some("OnHealth")),
        (name: "healed", type: "bool"),
        (name: "waited", type: "bool"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "self.set.label", pins: {"Value": "started"}),
                (id: 3, key: "event.Tick"),
                (id: 4, key: "self.set.ticks"),
                (id: 5, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 6, key: "self.get.ticks"),
                (id: 7, key: "event.EndPlay"),
                (id: 8, key: "native.set_global", pins: {"name": "counter_ended", "value": 1.0}),
                (id: 9, key: "on.Inventory.item_added"),
                (id: 10, key: "self.set.last_item"),
                (id: 11, key: "self.set.last_count"),
                (id: 12, key: "latent.Delay", pins: {"Duration": 1.0}),
                (id: 13, key: "self.set.waited", pins: {"Value": true}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (12, "exec")),
                (from: (12, "then"), to: (13, "exec")),
                (from: (3, "then"), to: (4, "exec")),
                (from: (6, "Value"), to: (5, "A")),
                (from: (5, "Result"), to: (4, "Value")),
                (from: (7, "then"), to: (8, "exec")),
                (from: (9, "then"), to: (10, "exec")),
                (from: (9, "name"), to: (10, "Value")),
                (from: (10, "then"), to: (11, "exec")),
                (from: (9, "count"), to: (11, "Value")),
            ],
        ),
    ],
    functions: [
        (
            name: "total",
            outputs: [
                (name: "sum", type: "i32"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "function.Return"),
                (id: 3, key: "math.Multiply.i32", pins: {"B": 10.0}),
                (id: 4, key: "self.get.ticks"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (4, "Value"), to: (3, "A")),
                (from: (3, "Result"), to: (2, "sum")),
            ],
        ),
        (
            name: "OnHealth",
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "self.set.healed", pins: {"Value": true}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
            ],
        ),
    ],
)
"#;

const DOOR_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "kinds", type: "i32"),
        (name: "divisor", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "call.Inventory.add_item", pins: {"name": "key", "count": 3.0}),
                (id: 3, key: "self.set.kinds"),
                (id: 4, key: "event.FixedTick"),
                (id: 5, key: "self.set.kinds"),
                (id: 6, key: "math.Divide.i32", pins: {"A": 100.0}),
                (id: 7, key: "self.get.divisor"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "Result"), to: (3, "Value")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (4, "then"), to: (5, "exec")),
                (from: (7, "Value"), to: (6, "B")),
                (from: (6, "Result"), to: (5, "Value")),
            ],
        ),
    ],
)
"#;

/// A fresh directory of graph files under the target directory.
fn graph_dir(test: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = common::workspace_root()
        .join("target")
        .join("ackee-test-graphs")
        .join(format!("{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        write(&dir, name, text);
    }
    dir
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(format!("{name}.graph.ron")), text).unwrap();
}

fn setup(test: &str, files: &[(&str, &str)]) -> (World, ScriptHost, PathBuf) {
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, common::probe_rust("a"))
        .unwrap();
    let dir = graph_dir(test, files);
    let id = host
        .load_graph_module(&mut world, "graphs", &dir)
        .unwrap_or_else(|e| panic!("{e}"));
    let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
    assert_eq!(info.language, Language::Graph);
    (world, host, dir)
}

fn property(
    host: &ScriptHost,
    world: &World,
    entity: ackee_ecs::Entity,
    ty: &str,
    name: &str,
) -> PropertyValue {
    host.get_property(world, entity, ty, name)
        .unwrap_or_else(|| panic!("{ty} has no {name}"))
}

#[test]
fn graph_components_live_beside_rust_components() {
    let (mut world, mut host, _dir) = setup(
        "beside",
        &[("Counter", COUNTER_GRAPH), ("Door", DOOR_GRAPH)],
    );
    let names = host.type_names();
    assert!(
        names.contains(&COUNTER.to_owned()) && names.contains(&DOOR.to_owned()),
        "{names:?}"
    );
    let (_, info) = host.modules().find(|(_, i)| i.name == "graphs").unwrap();
    assert_eq!(info.component_types, ["Counter", "Door"]);
    assert_eq!(info.language_label(), "Graph (format 1)");
    let fields: Vec<String> = host.fields(COUNTER).into_iter().map(|f| f.name).collect();
    assert_eq!(
        fields,
        [
            "ticks",
            "speed",
            "label",
            "last_item",
            "last_count",
            "health",
            "healed",
            "waited"
        ]
    );

    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, INVENTORY).unwrap();
    host.add_script(&mut world, entity, COUNTER).unwrap();
    host.add_script(&mut world, entity, DOOR).unwrap();
    assert_eq!(
        property(&host, &world, entity, COUNTER, "speed"),
        PropertyValue::F32(2.0)
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "label"),
        PropertyValue::String("idle".into())
    );

    for _ in 0..3 {
        host.update(&mut world, 0.25);
    }
    // BeginPlay, then a Tick per update; variables live in the component's memory.
    assert_eq!(
        property(&host, &world, entity, COUNTER, "ticks"),
        PropertyValue::I32(3)
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "label"),
        PropertyValue::String("started".into())
    );
    // The Door called the Rust Inventory, and the event it emitted reached the Counter.
    assert_eq!(
        property(&host, &world, entity, DOOR, "kinds"),
        PropertyValue::I32(2)
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "last_item"),
        PropertyValue::String("key".into())
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "last_count"),
        PropertyValue::I32(3)
    );
    // The Delay after BeginPlay hasn't passed yet; one more second of updates finishes it.
    assert_eq!(
        property(&host, &world, entity, COUNTER, "waited"),
        PropertyValue::Bool(false)
    );
    for _ in 0..4 {
        host.update(&mut world, 0.25);
    }
    assert_eq!(
        property(&host, &world, entity, COUNTER, "waited"),
        PropertyValue::Bool(true)
    );

    // Properties are set through reflection like any component's.
    host.set_property(&mut world, entity, COUNTER, "ticks", PropertyValue::I32(40))
        .unwrap();
    assert!(
        host.set_property(
            &mut world,
            entity,
            COUNTER,
            "ticks",
            PropertyValue::Bool(true)
        )
        .is_err()
    );

    // The host calls graph functions, and Rust code calls them through the engine.
    assert_eq!(
        host.call_function(&mut world, entity, COUNTER, "total", &[])
            .unwrap(),
        Some(PropertyValue::I32(400))
    );
    let other = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, other, INVENTORY).unwrap();
    assert_eq!(
        host.call_function(
            &mut world,
            other,
            INVENTORY,
            "total_of",
            &[
                PropertyValue::Entity(entity.to_bits()),
                PropertyValue::String("Counter".into())
            ],
        )
        .unwrap(),
        Some(PropertyValue::I32(400))
    );

    // Despawning runs EndPlay.
    host.despawn(&mut world, entity);
    assert_eq!(
        world
            .resource::<Globals>()
            .and_then(|g| g.0.get("counter_ended").copied()),
        Some(1.0)
    );
}

const MOVER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "name", type: "string"),
        (name: "other_name", type: "string"),
        (name: "screen", type: "vec2"),
        (name: "jumping", type: "bool", default: Some(true)),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Tick"),
                (id: 2, key: "native.set_location"),
                (id: 3, key: "math.Add.vec3", pins: {"B": [1.0, 0.0, 0.0]}),
                (id: 4, key: "native.location"),
                (id: 5, key: "native.set_rotation"),
                (id: 6, key: "math.RotationY.quat", pins: {"Angle": 0.5}),
                (id: 7, key: "self.set.name"),
                (id: 8, key: "native.entity_name"),
                (id: 9, key: "self.set.other_name"),
                (id: 10, key: "native.entity_name"),
                (id: 11, key: "native.find_entity", pins: {"name": "Other"}),
                (id: 12, key: "self.set.screen"),
                (id: 13, key: "native.ui_screen_size"),
                (id: 14, key: "self.set.jumping"),
                (id: 15, key: "native.action_down", pins: {"name": "Jump"}),
                (id: 16, key: "native.despawn"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (4, "Result"), to: (3, "A")),
                (from: (3, "Result"), to: (2, "location")),
                (from: (2, "then"), to: (5, "exec")),
                (from: (6, "Result"), to: (5, "rotation")),
                (from: (5, "then"), to: (7, "exec")),
                (from: (8, "Result"), to: (7, "Value")),
                (from: (7, "then"), to: (9, "exec")),
                (from: (11, "Result"), to: (10, "entity")),
                (from: (10, "Result"), to: (9, "Value")),
                (from: (9, "then"), to: (12, "exec")),
                (from: (13, "Result"), to: (12, "Value")),
                (from: (12, "then"), to: (14, "exec")),
                (from: (15, "Result"), to: (14, "Value")),
                (from: (14, "then"), to: (16, "exec")),
                (from: (11, "Result"), to: (16, "entity")),
            ],
        ),
    ],
)"#;

/// Engine functions that act for the component: its transform, names, UI, input and
/// despawns, through the same API modules use.
#[test]
fn graphs_use_engine_functions_for_their_entity() {
    const MOVER: &str = "graphs.Mover";
    let (mut world, mut host, _dir) = setup("context", &[("Mover", MOVER_GRAPH)]);
    let entity = world.spawn_bundle((
        Transform::from_translation(ackee_core::math::Vec3::new(0.0, 2.0, 0.0)),
        ackee_scene::Name("Crate".into()),
    ));
    let other = world.spawn_bundle((Transform::default(), ackee_scene::Name("Other".into())));
    host.add_script(&mut world, entity, MOVER).unwrap();

    host.update(&mut world, 0.1);
    let transform = *world.get::<Transform>(entity).unwrap();
    assert_eq!(transform.translation.to_array(), [1.0, 2.0, 0.0]);
    assert_eq!(
        transform.rotation,
        ackee_core::math::Quat::from_rotation_y(0.5)
    );
    assert_eq!(
        property(&host, &world, entity, MOVER, "name"),
        PropertyValue::String("Crate".into())
    );
    assert_eq!(
        property(&host, &world, entity, MOVER, "other_name"),
        PropertyValue::String("Other".into())
    );
    let PropertyValue::Vec2([_, height]) = property(&host, &world, entity, MOVER, "screen") else {
        panic!("the screen size is a vec2");
    };
    assert_eq!(height, 720.0, "UI units are 720 tall");
    assert_eq!(
        property(&host, &world, entity, MOVER, "jumping"),
        PropertyValue::Bool(false),
        "no input map: no action is down"
    );
    assert!(!world.is_alive(other), "despawned at the end of the update");

    // Tools can't call them: they need a component's callback.
    let error = host
        .call_native(&mut world, "location", &[PropertyValue::Entity(0)])
        .unwrap_err();
    assert!(
        error.to_string().contains("inside its callbacks"),
        "{error}"
    );
    assert!(
        host.native_functions()
            .iter()
            .any(|f| f.name == "move_character"),
        "graphs see every engine function"
    );
}

#[test]
fn replicated_graph_variables_notify_and_runtime_errors_stay_contained() {
    let (mut world, mut host, _dir) = setup(
        "notify",
        &[("Counter", COUNTER_GRAPH), ("Door", DOOR_GRAPH)],
    );
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, COUNTER).unwrap();
    host.update(&mut world, 0.1);
    assert!(
        host.notify_replicated(&mut world, entity, COUNTER, "health")
            .unwrap()
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "healed"),
        PropertyValue::Bool(true)
    );
    assert!(
        !host
            .notify_replicated(&mut world, entity, COUNTER, "ticks")
            .unwrap()
    );

    // The Door divides by a zero `divisor` every fixed tick: the error is logged, the
    // instance survives, and a divisor makes it work.
    let door = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, door, INVENTORY).unwrap();
    host.add_script(&mut world, door, DOOR).unwrap();
    host.update(&mut world, 0.1);
    host.fixed_update(&mut world, 1.0 / 60.0);
    assert_eq!(
        property(&host, &world, door, DOOR, "kinds"),
        PropertyValue::I32(2)
    );
    host.set_property(&mut world, door, DOOR, "divisor", PropertyValue::I32(4))
        .unwrap();
    host.fixed_update(&mut world, 1.0 / 60.0);
    assert_eq!(
        property(&host, &world, door, DOOR, "kinds"),
        PropertyValue::I32(25)
    );
    // The counter kept ticking through all of it.
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, COUNTER, "ticks"),
        PropertyValue::I32(3)
    );
}

#[test]
fn graph_hot_reload_keeps_changed_variables_and_applies_new_defaults() {
    let (mut world, mut host, dir) = setup("reload", &[("Counter", COUNTER_GRAPH)]);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, COUNTER).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    // `ticks` and `label` changed at run time; `speed` still has its default.
    assert_eq!(
        property(&host, &world, entity, COUNTER, "ticks"),
        PropertyValue::I32(3)
    );

    let edited = COUNTER_GRAPH
        .replace(
            r#"(name: "speed", type: "f32", default: Some(2.0)),"#,
            r#"(name: "speed", type: "f32", default: Some(5.0)),
        (name: "bonus", type: "i32", default: Some(7.0)),"#,
        )
        .replace(
            r#"(name: "label", type: "string", default: Some("idle")),"#,
            r#"(name: "label", type: "string", default: Some("waiting")),"#,
        )
        .replace(r#"pins: {"B": 1.0}"#, r#"pins: {"B": 2.0}"#);
    write(&dir, "Counter", &edited);
    let (id, _) = host.modules().find(|(_, i)| i.name == "graphs").unwrap();
    let report = host
        .reload_module(&mut world, id)
        .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.module, "graphs");
    assert_eq!(report.instances_migrated, 1);

    assert_eq!(
        property(&host, &world, entity, COUNTER, "ticks"),
        PropertyValue::I32(3)
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "label"),
        PropertyValue::String("started".into())
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "speed"),
        PropertyValue::F32(5.0)
    );
    assert_eq!(
        property(&host, &world, entity, COUNTER, "bonus"),
        PropertyValue::I32(7)
    );
    // The new code runs: ticks now count by two.
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, COUNTER, "ticks"),
        PropertyValue::I32(5)
    );

    // A graph that doesn't compile is refused and the previous version keeps running.
    write(
        &dir,
        "Counter",
        &edited.replace(
            r#"(from: (5, "Result"), to: (4, "Value")),"#,
            r#"(from: (5, "Result"), to: (2, "exec")),"#,
        ),
    );
    match host.reload_module(&mut world, id) {
        Err(ScriptError::GraphInvalid { path, messages }) => {
            assert!(path.ends_with("Counter.graph.ron"));
            assert!(
                messages
                    .iter()
                    .any(|m| m.contains("execution pin to a value pin")),
                "{messages:?}"
            );
        }
        other => panic!("expected a compile error, got {other:?}"),
    }
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, COUNTER, "ticks"),
        PropertyValue::I32(7)
    );

    // Loading a module whose graphs don't compile fails.
    let broken = graph_dir(
        "broken",
        &[(
            "Bad",
            r#"(version: 1, variables: [(name: "x", type: "Nope")])"#,
        )],
    );
    match host.load_graph_module(&mut world, "broken", &broken) {
        Err(ScriptError::GraphInvalid { messages, .. }) => {
            assert!(messages.iter().any(|m| m.contains("Nope")), "{messages:?}");
        }
        other => panic!("expected a compile error, got {other:?}"),
    }
}
