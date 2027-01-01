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

/// A rule in a rules file (ADR 0159) calls a graph's function, as it does any component's.
#[test]
fn a_data_rule_calls_a_graph_function() {
    let (mut world, mut host, _dir) = setup("data_rule", &[("Counter", COUNTER_GRAPH)]);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, COUNTER).unwrap();
    let file = ackee_scene::rules_file::RulesFile::parse(&format!(
        "(rules: [(name: \"heal\", call: \"{COUNTER}.OnHealth\")])"
    ))
    .unwrap();
    host.set_data_rules(&mut world, "test.ron", &file);
    assert_eq!(host.data_rules()[0].problem, None);
    assert_eq!(
        property(&host, &world, entity, COUNTER, "healed"),
        PropertyValue::Bool(false)
    );
    world.insert_resource(host);
    let system = world
        .resource::<ackee_ecs::ExternalSystems>()
        .unwrap()
        .systems()
        .iter()
        .find(|s| s.label == "rules.heal")
        .cloned()
        .expect("the rule is a system");
    let ackee_ecs::ExternalBody::Exclusive(run) = &system.body else {
        panic!("rules run alone");
    };
    run(&mut world);
    let host = world.resource::<ScriptHost>().unwrap();
    assert_eq!(
        property(host, &world, entity, COUNTER, "healed"),
        PropertyValue::Bool(true)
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

// ----- ABI 1.14 character nodes ------------------------------------------------------------

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::Entity;
use ackee_script_host::{CharacterApi, CharacterParameter};
use std::sync::{Arc, Mutex};

/// A character API that records what a graph asked for, so the nodes can be exercised at the VM
/// level without the engine's animation stack behind them. `common::check_character` covers the
/// real systems; this covers the wiring from a node, through the host table, to the API.
#[derive(Debug, Clone, Default)]
struct RecordingCharacters {
    calls: Arc<Mutex<Vec<String>>>,
    /// What the last evaluation of the graph fired, as (clip, name). A test moves this on to say
    /// that the animation graphs have run again.
    events: Arc<Mutex<Vec<(String, String)>>>,
}

impl RecordingCharacters {
    fn record(&self, what: String) -> bool {
        self.calls.lock().unwrap().push(what);
        true
    }

    fn taken(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// Stands in for one evaluation of the entity's animation graph: what it fired replaces what
    /// the evaluation before it fired, which is what the engine's component does.
    fn fire(&self, events: &[(&str, &str)]) {
        *self.events.lock().unwrap() = events
            .iter()
            .map(|(clip, name)| ((*clip).to_owned(), (*name).to_owned()))
            .collect();
    }
}

impl CharacterApi for RecordingCharacters {
    fn set_parameter(
        &self,
        _: &mut World,
        _: Entity,
        name: &str,
        value: CharacterParameter,
    ) -> bool {
        self.record(format!("set {name} = {value:?}"))
    }

    fn parameter(&self, _: &World, _: Entity, name: &str) -> Option<CharacterParameter> {
        match name {
            "speed" => Some(CharacterParameter::Float(4.5)),
            "is_moving" => Some(CharacterParameter::Bool(true)),
            "weapon" => Some(CharacterParameter::Text("Rifle".into())),
            _ => None,
        }
    }

    fn play_graph(&self, _: &mut World, _: Entity, path: &str) -> bool {
        self.record(format!("graph {path}"))
    }

    fn current_state(&self, _: &World, _: Entity, machine: &str) -> Option<String> {
        (machine == "Locomotion").then(|| "Move".to_owned())
    }

    fn animation_event_count(&self, _: &World, _: Entity) -> usize {
        self.events.lock().unwrap().len()
    }

    fn animation_event(&self, _: &World, _: Entity, index: usize) -> Option<(String, String)> {
        self.events.lock().unwrap().get(index).cloned()
    }

    fn ik_set_target(
        &self,
        _: &mut World,
        _: Entity,
        chain: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        self.record(format!(
            "ik {chain} {position} rotated={} {weight}",
            rotation.is_some()
        ))
    }

    fn ik_clear_target(&self, _: &mut World, _: Entity, chain: &str) -> bool {
        self.record(format!("clear ik {chain}"))
    }

    fn ik_set_target_socket(
        &self,
        _: &mut World,
        _: Entity,
        chain: &str,
        _: Entity,
        socket: &str,
        _: f32,
    ) -> bool {
        self.record(format!("ik {chain} on {socket}"))
    }

    fn look_at(&self, _: &mut World, _: Entity, chain: &str, target: Vec3, weight: f32) -> bool {
        self.record(format!("look {chain} {target} {weight}"))
    }

    fn clear_look_at(&self, _: &mut World, _: Entity, chain: &str) -> bool {
        self.record(format!("clear look {chain}"))
    }

    fn set_foot_placement(&self, _: &mut World, _: Entity, enabled: bool) -> bool {
        self.record(format!("feet {enabled}"))
    }

    fn socket_transform(&self, _: &World, _: Entity, name: &str) -> Option<(Vec3, Quat)> {
        (name == "Grip").then(|| (Vec3::new(0.5, 1.5, 0.0), Quat::IDENTITY))
    }

    fn set_morph_weight(&self, _: &mut World, _: Entity, name: &str, weight: f32) -> bool {
        self.record(format!("morph {name} {weight}"))
    }

    fn morph_weight(&self, _: &World, _: Entity, name: &str) -> f32 {
        if name == "jawOpen" { 0.5 } else { 0.0 }
    }

    fn set_face_weight(&self, _: &mut World, _: Entity, name: &str, weight: f32) -> bool {
        self.record(format!("face {name} {weight}"))
    }

    fn play_face_performance(&self, _: &mut World, _: Entity, path: &str, looping: bool) -> bool {
        self.record(format!("perform {path} looping={looping}"))
    }

    fn stop_face(&self, _: &mut World, _: Entity) -> bool {
        self.record("stop face".into())
    }

    fn set_variant(&self, _: &mut World, _: Entity, name: &str) -> bool {
        self.record(format!("variant {name}"))
    }

    fn set_wind(&self, _: &mut World, wind: [f32; 3]) -> bool {
        self.record(format!("wind {wind:?}"))
    }

    fn wind(&self, _: &World) -> [f32; 3] {
        [-0.5, 0.0, 2.2]
    }
}

const ACTOR_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "speed", type: "f32"),
        (name: "state", type: "string"),
        (name: "grip", type: "vec3"),
        (name: "jaw", type: "f32"),
        (name: "breeze", type: "vec3"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Tick"),
                (id: 2, key: "native.set_animation_parameter_f32", pins: {"name": "speed", "value": 3.0}),
                (id: 3, key: "self.set.speed"),
                (id: 4, key: "native.animation_parameter_f32", pins: {"name": "speed"}),
                (id: 5, key: "self.set.state"),
                (id: 6, key: "native.animation_state", pins: {"machine": "Locomotion"}),
                (id: 7, key: "native.look_at", pins: {"chain": "Head", "target": [0.0, 1.5, -5.0], "weight": 1.0}),
                (id: 8, key: "self.set.grip"),
                (id: 9, key: "native.socket_position", pins: {"socket": "Grip"}),
                (id: 10, key: "native.set_morph_weight", pins: {"target": "jawOpen", "weight": 0.25}),
                (id: 11, key: "self.set.jaw"),
                (id: 12, key: "native.morph_weight", pins: {"target": "jawOpen"}),
                (id: 13, key: "native.set_character_variant", pins: {"variant": "Winter"}),
                (id: 14, key: "native.set_wind", pins: {"wind": [1.0, 0.0, -2.0]}),
                (id: 15, key: "self.set.breeze"),
                (id: 16, key: "native.wind"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (4, "Result"), to: (3, "Value")),
                (from: (3, "then"), to: (5, "exec")),
                (from: (6, "Result"), to: (5, "Value")),
                (from: (5, "then"), to: (7, "exec")),
                (from: (7, "then"), to: (8, "exec")),
                (from: (9, "Result"), to: (8, "Value")),
                (from: (8, "then"), to: (10, "exec")),
                (from: (10, "then"), to: (11, "exec")),
                (from: (12, "Result"), to: (11, "Value")),
                (from: (11, "then"), to: (13, "exec")),
                (from: (13, "then"), to: (14, "exec")),
                (from: (14, "then"), to: (15, "exec")),
                (from: (16, "Result"), to: (15, "Value")),
            ],
        ),
    ],
)"#;

/// The ABI 1.14 character nodes, from a component graph through the host table to the engine's
/// character API - the same path a C++ or Rust module's calls take.
#[test]
fn graphs_drive_characters_through_the_character_nodes() {
    const ACTOR: &str = "graphs.Actor";
    let (mut world, mut host, _dir) = setup("characters", &[("Actor", ACTOR_GRAPH)]);
    let recorder = RecordingCharacters::default();
    host.set_character_api(Some(Box::new(recorder.clone())));
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, ACTOR).unwrap();

    host.update(&mut world, 0.1);

    assert_eq!(
        property(&host, &world, entity, ACTOR, "speed"),
        PropertyValue::F32(4.5),
        "the parameter node read what the API holds"
    );
    assert_eq!(
        property(&host, &world, entity, ACTOR, "state"),
        PropertyValue::String("Move".into())
    );
    assert_eq!(
        property(&host, &world, entity, ACTOR, "grip"),
        PropertyValue::Vec3([0.5, 1.5, 0.0])
    );
    assert_eq!(
        property(&host, &world, entity, ACTOR, "jaw"),
        PropertyValue::F32(0.5)
    );
    assert_eq!(
        property(&host, &world, entity, ACTOR, "breeze"),
        PropertyValue::Vec3([-0.5, 0.0, 2.2]),
        "the wind node read what the API holds"
    );
    assert_eq!(
        recorder.taken(),
        [
            "set speed = Float(3.0)",
            "look Head [0, 1.5, -5] 1",
            "morph jawOpen 0.25",
            "variant Winter",
            "wind [1.0, 0.0, -2.0]",
        ],
        "every node reached the API, in the order the graph runs them",
    );

    // Every character node is in the registry graphs and the editor read from.
    for name in [
        "animation_event_count",
        "animation_event_name",
        "animation_event_clip",
        "animation_event_fired",
        "set_animation_parameter_f32",
        "set_animation_parameter_bool",
        "set_animation_parameter_i32",
        "set_animation_parameter_vec3",
        "set_animation_parameter_text",
        "animation_parameter_f32",
        "animation_parameter_bool",
        "animation_parameter_i32",
        "animation_parameter_vec3",
        "animation_parameter_text",
        "play_animation_graph",
        "animation_state",
        "set_ik_target",
        "set_ik_target_rotated",
        "clear_ik_target",
        "set_ik_target_socket",
        "look_at",
        "clear_look_at",
        "set_foot_placement",
        "socket_position",
        "socket_rotation",
        "set_morph_weight",
        "morph_weight",
        "set_face_weight",
        "play_face_performance",
        "stop_face",
        "set_character_variant",
        "set_wind",
        "wind",
        // ABI 1.15: the weather, the clock and looping sounds.
        "weather_field",
        "weather_set_field",
        "weather_set_preset",
        "time_of_day",
        "set_time_of_day",
        "sun_direction",
        "sound_play_loop",
        "sound_set_volume",
        "sound_stop",
        // ABI 1.19: reverb on a bus.
        "sound_set_reverb",
        "sound_clear_reverb",
    ] {
        assert!(
            host.native_functions().iter().any(|f| f.name == name),
            "`native.{name}` is missing from the node catalogue",
        );
    }

    // The weather-field pin is an enum rather than a string, so the editor offers the ten
    // names rather than asking anyone to spell one. It is built from the ABI's own list, not
    // looked up in the registry: a scene that loads no modules at all still has ten fields.
    let field = host
        .native_functions()
        .into_iter()
        .find(|f| f.name == "weather_field")
        .expect("the node is there");
    match &field.params.first().expect("a field pin").ty {
        ackee_reflect::TypeDesc::Enum(desc) => {
            assert_eq!(desc.name, "WeatherField");
            assert_eq!(desc.values.len(), 10, "{:?}", desc.values);
            assert_eq!(desc.values[0], ("CloudCover".to_owned(), 0));
            assert_eq!(desc.values[9], ("Temperature".to_owned(), 9));
        }
        other => panic!("the field pin is {other:?}, not an enum"),
    }
}

/// A graph that counts footsteps: every tick it asks whether its own entity's graph fired one and
/// adds to a tally when it did, and records what the last evaluation fired for a test to read.
const WALKER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "steps", type: "i32"),
        (name: "fired", type: "i32"),
        (name: "clip", type: "string"),
        (name: "name", type: "string"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Tick"),
                (id: 2, key: "native.animation_event_fired", pins: {"name": "Footstep"}),
                (id: 3, key: "flow.Branch"),
                (id: 4, key: "self.get.steps"),
                (id: 5, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 6, key: "self.set.steps"),
                (id: 7, key: "native.animation_event_count"),
                (id: 8, key: "self.set.fired"),
                (id: 9, key: "native.animation_event_clip", pins: {"index": 0.0}),
                (id: 10, key: "self.set.clip"),
                (id: 11, key: "native.animation_event_name", pins: {"index": 0.0}),
                (id: 12, key: "self.set.name"),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Result"), to: (3, "Condition")),
                (from: (3, "True"), to: (6, "exec")),
                (from: (4, "Value"), to: (5, "A")),
                (from: (5, "Result"), to: (6, "Value")),
                (from: (6, "then"), to: (8, "exec")),
                (from: (7, "Result"), to: (8, "Value")),
                (from: (8, "then"), to: (10, "exec")),
                (from: (9, "Result"), to: (10, "Value")),
                (from: (10, "then"), to: (12, "exec")),
                (from: (11, "Result"), to: (12, "Value")),
            ],
        ),
    ],
)"#;

/// A component graph hears a clip's notify, and hears it once.
///
/// The events of an evaluation stand until the next one replaces them, so a graph that ticks
/// twice between evaluations would tally the same footstep twice if the once-ness were the
/// reader's business rather than the engine's. Here the recorder is moved on between updates the
/// way `update_animation_graphs` moves the component's list on, and the tally stays at one.
#[test]
fn a_graph_hears_a_clip_notify_exactly_once() {
    const WALKER: &str = "graphs.Walker";
    let (mut world, mut host, _dir) = setup("notifies", &[("Walker", WALKER_GRAPH)]);
    let recorder = RecordingCharacters::default();
    host.set_character_api(Some(Box::new(recorder.clone())));
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, WALKER).unwrap();

    // Nothing has been played yet, so nothing has fired.
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WALKER, "steps"),
        PropertyValue::I32(0),
        "a graph that fired nothing gives the tally nothing",
    );

    // One evaluation fires a footstep. The graph sees it, and sees which clip it came from.
    recorder.fire(&[("Walk", "Footstep")]);
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WALKER, "steps"),
        PropertyValue::I32(1)
    );
    assert_eq!(
        property(&host, &world, entity, WALKER, "fired"),
        PropertyValue::I32(1),
        "the count node saw one event",
    );
    assert_eq!(
        property(&host, &world, entity, WALKER, "clip"),
        PropertyValue::String("Walk".into())
    );
    assert_eq!(
        property(&host, &world, entity, WALKER, "name"),
        PropertyValue::String("Footstep".into())
    );

    // The next evaluation fires nothing, and the tally stays where it was: the footstep was
    // offered for one evaluation and is gone.
    recorder.fire(&[]);
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WALKER, "steps"),
        PropertyValue::I32(1),
        "the footstep was counted once, not once a tick",
    );
    assert_eq!(
        property(&host, &world, entity, WALKER, "fired"),
        PropertyValue::I32(1),
        "and the branch did not run again, so the count it recorded stands",
    );

    // An event of another name is not a footstep.
    recorder.fire(&[("Run", "Shout")]);
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WALKER, "steps"),
        PropertyValue::I32(1),
        "a notify of another name is another notify",
    );
}

/// A graph that flinches at thunder: it counts the bolts it hears and records how far off the
/// last one was, and separately counts the times the weather was asked for something new.
const STORMWATCH_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "bolts", type: "i32"),
        (name: "distance", type: "f32"),
        (name: "changes", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Lightning"),
                (id: 2, key: "self.get.bolts"),
                (id: 3, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 4, key: "self.set.bolts"),
                (id: 5, key: "self.set.distance"),
                (id: 6, key: "event.WeatherChanged"),
                (id: 7, key: "self.get.changes"),
                (id: 8, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 9, key: "self.set.changes"),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Value"), to: (3, "A")),
                (from: (3, "Result"), to: (4, "Value")),
                (from: (4, "then"), to: (5, "exec")),
                (from: (1, "Distance"), to: (5, "Value")),
                (from: (6, "then"), to: (9, "exec")),
                (from: (7, "Value"), to: (8, "A")),
                (from: (8, "Result"), to: (9, "Value")),
            ],
        ),
    ],
)"#;

/// The weather's events reach a graph through the same registry physics contacts do.
///
/// The weather happens to the world rather than to an entity, so the engine publishes each
/// event to every scripted entity and the dispatch runs only the handlers that exist; what is
/// checked here is the other half of that — that `event.Lightning` and `event.WeatherChanged`
/// are nodes, that they are matched by the `weather` pseudo-component, and that the bolt's
/// distance comes out of the pin.
#[test]
fn a_graph_hears_the_weathers_events() {
    const WATCH: &str = "graphs.Stormwatch";
    let (mut world, mut host, _dir) = setup("weather_events", &[("Stormwatch", STORMWATCH_GRAPH)]);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, WATCH).unwrap();
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WATCH, "bolts"),
        PropertyValue::I32(0),
        "a quiet day",
    );

    let event = |name: &str, args: Vec<PropertyValue>| ackee_script_host::ScriptEvent {
        entity,
        component: "weather".to_owned(),
        name: name.to_owned(),
        args,
    };
    host.publish(vec![
        event("WeatherChanged", Vec::new()),
        event(
            "Lightning",
            vec![
                PropertyValue::Vec3([300.0, 0.0, -400.0]),
                PropertyValue::F32(500.0),
            ],
        ),
    ]);
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WATCH, "bolts"),
        PropertyValue::I32(1)
    );
    assert_eq!(
        property(&host, &world, entity, WATCH, "distance"),
        PropertyValue::F32(500.0),
        "the distance pin carries how far off the bolt was",
    );
    assert_eq!(
        property(&host, &world, entity, WATCH, "changes"),
        PropertyValue::I32(1)
    );

    // Nothing published, nothing heard: the handlers run on the event, not on the tick.
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, WATCH, "bolts"),
        PropertyValue::I32(1)
    );
    assert_eq!(
        property(&host, &world, entity, WATCH, "changes"),
        PropertyValue::I32(1)
    );
}

/// Phase 36's engine nodes: several results on their own pins, the hierarchy, spawning and
/// liveness, and a latent preload the engine refuses, which leaves by `Failed`.
const REACH_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "child", type: "entity"),
        (name: "children", type: "i32"),
        (name: "alive", type: "bool"),
        (name: "location", type: "vec3"),
        (name: "scale", type: "vec3"),
        (name: "preload_failed", type: "bool"),
        (name: "preload_completed", type: "bool"),
        (name: "mouse_inside", type: "bool", default: Some(true)),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "native.spawn"),
                (id: 3, key: "self.set.child"),
                (id: 4, key: "native.find_entity", pins: {"name": "Crate"}),
                (id: 5, key: "native.set_parent", pins: {"keep_world_transform": true}),
                (id: 6, key: "native.preload", pins: {"path": ""}),
                (id: 7, key: "self.set.preload_failed", pins: {"Value": true}),
                (id: 8, key: "self.set.preload_completed", pins: {"Value": true}),
                (id: 10, key: "event.Tick"),
                (id: 11, key: "self.set.children"),
                (id: 12, key: "native.child_count"),
                (id: 13, key: "self.set.alive"),
                (id: 14, key: "native.is_alive"),
                (id: 15, key: "self.get.child"),
                (id: 16, key: "self.set.location"),
                (id: 17, key: "native.transform"),
                (id: 18, key: "self.set.scale"),
                (id: 19, key: "self.set.mouse_inside"),
                (id: 20, key: "native.mouse_position"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (2, "Result"), to: (3, "Value")),
                (from: (3, "then"), to: (5, "exec")),
                (from: (2, "Result"), to: (5, "entity")),
                (from: (4, "Result"), to: (5, "parent")),
                (from: (5, "then"), to: (6, "exec")),
                (from: (6, "Failed"), to: (7, "exec")),
                (from: (6, "Completed"), to: (8, "exec")),
                (from: (10, "then"), to: (11, "exec")),
                (from: (12, "Result"), to: (11, "Value")),
                (from: (11, "then"), to: (13, "exec")),
                (from: (15, "Value"), to: (14, "entity")),
                (from: (14, "Result"), to: (13, "Value")),
                (from: (13, "then"), to: (16, "exec")),
                (from: (17, "location"), to: (16, "Value")),
                (from: (16, "then"), to: (18, "exec")),
                (from: (17, "scale"), to: (18, "Value")),
                (from: (18, "then"), to: (19, "exec")),
                (from: (20, "inside"), to: (19, "Value")),
            ],
        ),
    ],
)"#;

#[test]
fn graphs_reach_the_hierarchy_and_several_results_and_latent_calls_fail_cleanly() {
    const REACH: &str = "graphs.Reach";
    let (mut world, mut host, _dir) = setup("reach", &[("Reach", REACH_GRAPH)]);
    let entity = world.spawn_bundle((
        Transform::from_translation(ackee_core::math::Vec3::new(1.0, 2.0, 3.0)),
        ackee_scene::Name("Crate".into()),
    ));
    host.add_script(&mut world, entity, REACH).unwrap();

    host.update(&mut world, 0.1);
    let PropertyValue::Entity(child) = property(&host, &world, entity, REACH, "child") else {
        panic!("the spawned entity is an entity");
    };
    assert_ne!(child, 0, "spawn answers a new entity");
    assert_eq!(
        property(&host, &world, entity, REACH, "children"),
        PropertyValue::I32(1),
        "the spawned entity is the crate's child"
    );
    assert_eq!(
        property(&host, &world, entity, REACH, "alive"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        property(&host, &world, entity, REACH, "location"),
        PropertyValue::Vec3([1.0, 2.0, 3.0]),
        "one output of a node with several"
    );
    assert_eq!(
        property(&host, &world, entity, REACH, "scale"),
        PropertyValue::Vec3([1.0, 1.0, 1.0]),
        "another output of the same node"
    );
    assert_eq!(
        property(&host, &world, entity, REACH, "mouse_inside"),
        PropertyValue::Bool(false),
        "no window: the mouse is nowhere"
    );

    // The refused preload is polled on the next tick and leaves by `Failed`.
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, REACH, "preload_failed"),
        PropertyValue::Bool(true)
    );
    assert_eq!(
        property(&host, &world, entity, REACH, "preload_completed"),
        PropertyValue::Bool(false)
    );

    let coverage = host.graph_coverage();
    assert!(
        coverage
            .iter()
            .all(|c| !c.nodes.is_empty() || c.excluded.is_some()),
        "every ABI call is a node or excluded with a reason"
    );
    let nodes = host.native_nodes();
    assert!(
        nodes
            .iter()
            .any(|n| n.function.name == "preload" && n.latent),
        "the preload is latent"
    );
    assert!(
        nodes.iter().all(|n| !n.function.name.contains('#')),
        "latent polls aren't nodes"
    );
}

const NAV_WALKER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "reached", type: "bool"),
        (name: "arrived", type: "bool"),
        (name: "gave_up", type: "bool"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "self.set.reached"),
                (id: 3, key: "native.find_path", pins: {"from": [-5.0, 0.0, -6.0], "to": [5.0, 0.0, -6.0]}),
                (id: 4, key: "native.move_to", pins: {"goal": [5.0, 0.0, -6.0], "speed": 6.0, "acceptance": 0.5}),
                (id: 5, key: "self.set.arrived", pins: {"Value": true}),
                (id: 6, key: "self.set.gave_up", pins: {"Value": true}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (3, "reached"), to: (2, "Value")),
                (from: (2, "then"), to: (4, "exec")),
                (from: (4, "Completed"), to: (5, "exec")),
                (from: (4, "Failed"), to: (6, "exec")),
            ],
        ),
    ],
)"#;

/// Phase 36e: a graph character walks a path round a wall with the latent `move_to`, and an
/// entity that can't walk (no character controller) leaves by `Failed`.
#[test]
fn a_graph_walks_round_a_wall_with_move_to() {
    use ackee_core::math::Vec3;
    use ackee_nav::{AgentType, NavInput, NavWorld, QueryFilter};
    use ackee_physics::{
        CharacterController, CharacterControllerDesc, Collider, ColliderDesc, Physics, ShapeDesc,
    };

    const WALKER: &str = "graphs.NavWalker";
    let (mut world, mut host, _dir) = setup("walker", &[("NavWalker", NAV_WALKER_GRAPH)]);
    let mut input = NavInput::default();
    input.add_box(Vec3::new(-15.0, -0.5, -15.0), Vec3::new(15.0, 0.0, 15.0));
    input.add_box(Vec3::new(-0.25, 0.0, -15.0), Vec3::new(0.25, 3.0, 9.0));
    let settings = ackee_nav::BakeSettings {
        bounds_min: Vec3::new(-15.0, -1.0, -15.0),
        bounds_max: Vec3::new(15.0, 8.0, 15.0),
        tile_size: 32,
        ..Default::default()
    };
    let data = ackee_nav::bake(&input, &settings, &[AgentType::human("human")]);
    world.insert_resource(NavWorld::new(
        data,
        vec![QueryFilter::default()],
        vec![String::new(); ackee_nav::MAX_AREAS],
    ));
    world.insert_resource(Physics::default());
    let cuboid = |centre: Vec3, half: [f32; 3]| {
        (
            Transform::from_translation(centre),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid { half_extents: half },
                ..Default::default()
            }),
        )
    };
    world.spawn_bundle(cuboid(Vec3::new(0.0, -0.25, 0.0), [15.0, 0.25, 15.0]));
    world.spawn_bundle(cuboid(Vec3::new(0.0, 1.5, -3.0), [0.25, 1.5, 12.0]));
    let walker = world.spawn_bundle((
        Transform::from_translation(Vec3::new(-5.0, 0.9, -6.0)),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.4,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
    ));
    let statue = world.spawn_bundle(Transform::from_translation(Vec3::new(-5.0, 0.0, -6.0)));
    host.add_script(&mut world, walker, WALKER).unwrap();
    host.add_script(&mut world, statue, WALKER).unwrap();

    for _ in 0..600 {
        host.update(&mut world, 1.0 / 60.0);
        // The engine steps physics on the fixed tick; this world steps it by hand.
        let mut physics = world.remove_resource::<Physics>().unwrap();
        physics.step(&mut world, std::time::Duration::from_secs_f32(1.0 / 60.0));
        world.insert_resource(physics);
        if property(&host, &world, walker, WALKER, "arrived") == PropertyValue::Bool(true) {
            break;
        }
    }
    assert_eq!(
        property(&host, &world, walker, WALKER, "reached"),
        PropertyValue::Bool(true),
        "the path goes round the wall"
    );
    assert_eq!(
        property(&host, &world, walker, WALKER, "arrived"),
        PropertyValue::Bool(true),
        "the walker reached the goal"
    );
    let at = world.get::<Transform>(walker).unwrap().translation;
    assert!(
        (at.x - 5.0).abs() < 0.6 && (at.z + 6.0).abs() < 0.6,
        "it stands at the goal: {at:?}"
    );
    assert_eq!(
        property(&host, &world, statue, WALKER, "gave_up"),
        PropertyValue::Bool(true),
        "an entity without a character controller can't walk"
    );
}

/// A nav world with a wall down the middle, its colliders, and a walker to put graphs on.
fn walking_world(world: &mut World) {
    use ackee_core::math::Vec3;
    use ackee_nav::{AgentType, NavInput, NavWorld, QueryFilter};
    use ackee_physics::{Collider, ColliderDesc, Physics, ShapeDesc};

    let mut input = NavInput::default();
    input.add_box(Vec3::new(-15.0, -0.5, -15.0), Vec3::new(15.0, 0.0, 15.0));
    input.add_box(Vec3::new(-0.25, 0.0, -15.0), Vec3::new(0.25, 3.0, 9.0));
    let settings = ackee_nav::BakeSettings {
        bounds_min: Vec3::new(-15.0, -1.0, -15.0),
        bounds_max: Vec3::new(15.0, 8.0, 15.0),
        tile_size: 32,
        ..Default::default()
    };
    let data = ackee_nav::bake(&input, &settings, &[AgentType::human("human")]);
    world.insert_resource(NavWorld::new(
        data,
        vec![QueryFilter::default()],
        vec![String::new(); ackee_nav::MAX_AREAS],
    ));
    world.insert_resource(Physics::default());
    let cuboid = |centre: Vec3, half: [f32; 3]| {
        (
            Transform::from_translation(centre),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid { half_extents: half },
                ..Default::default()
            }),
        )
    };
    world.spawn_bundle(cuboid(Vec3::new(0.0, -0.25, 0.0), [15.0, 0.25, 15.0]));
    world.spawn_bundle(cuboid(Vec3::new(0.0, 1.5, -3.0), [0.25, 1.5, 12.0]));
}

fn walker(world: &mut World, x: f32) -> ackee_ecs::Entity {
    use ackee_core::math::Vec3;
    use ackee_physics::{
        CharacterController, CharacterControllerDesc, Collider, ColliderDesc, ShapeDesc,
    };
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(x, 0.9, -6.0)),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.4,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
    ))
}

fn step_walkers(world: &mut World, host: &mut ScriptHost, frames: usize) {
    use ackee_physics::Physics;
    for _ in 0..frames {
        host.update(world, 1.0 / 60.0);
        let mut physics = world.remove_resource::<Physics>().unwrap();
        physics.step(world, std::time::Duration::from_secs_f32(1.0 / 60.0));
        world.insert_resource(physics);
    }
}

/// Phase 36c: a `move_to` whose graph goes mid-walk ends its walk. The VM's suspended latent
/// calls are cancelled when an instance drops: despawned through the host (at once), despawned
/// by the engine (at the host's next update), its component removed, and hot reloaded.
/// Neither `Completed` nor `Failed` runs for a graph that went.
#[test]
fn a_walk_ends_with_the_graph_that_started_it() {
    const WALKER: &str = "graphs.NavWalker";
    let (mut world, mut host, _dir) = setup("walk_ends", &[("NavWalker", NAV_WALKER_GRAPH)]);
    walking_world(&mut world);
    let walkers: Vec<_> = [-5.0, -6.0, -7.0, -8.0]
        .into_iter()
        .map(|x| {
            let entity = walker(&mut world, x);
            host.add_script(&mut world, entity, WALKER).unwrap();
            entity
        })
        .collect();
    step_walkers(&mut world, &mut host, 10);
    assert_eq!(
        ScriptHost::graph_walks(&world),
        4,
        "every walker is under way"
    );

    // Despawned through the host: its walk ends at once.
    assert!(host.despawn(&mut world, walkers[0]));
    assert_eq!(ScriptHost::graph_walks(&world), 3);
    // Despawned by the engine, which frees the component without the host: the walk ends at
    // the host's next update.
    assert!(world.despawn(walkers[1]));
    assert_eq!(ScriptHost::graph_walks(&world), 3);
    step_walkers(&mut world, &mut host, 1);
    assert_eq!(ScriptHost::graph_walks(&world), 2);
    // The component removed.
    assert!(host.remove_script(&mut world, walkers[2], WALKER));
    assert_eq!(ScriptHost::graph_walks(&world), 1);
    // Hot reloaded: the new instance has not begun the walk again, and the old one's has ended.
    let (graphs, _) = host.modules().find(|(_, i)| i.name == "graphs").unwrap();
    host.reload_module(&mut world, graphs).unwrap();
    assert_eq!(
        ScriptHost::graph_walks(&world),
        0,
        "nothing is left walking"
    );
    step_walkers(&mut world, &mut host, 5);
    assert_eq!(ScriptHost::graph_walks(&world), 0);
    assert_eq!(
        property(&host, &world, walkers[3], WALKER, "arrived"),
        PropertyValue::Bool(false)
    );
    assert_eq!(
        property(&host, &world, walkers[3], WALKER, "gave_up"),
        PropertyValue::Bool(false),
        "a cancelled walk neither completes nor fails"
    );
}

/// Phase 36c: an entity despawned while its graph waits ends its waits without running them:
/// a delay and a latent engine call alike.
const WAITER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "latent.Delay", pins: {"Duration": 0.5}),
                (id: 3, key: "native.set_global", pins: {"name": "after_delay", "value": 1.0}),
                (id: 4, key: "event.Tick"),
                (id: 5, key: "native.wait_for_animation_event", pins: {"name": "Step"}),
                (id: 6, key: "native.set_global", pins: {"name": "heard", "value": 1.0}),
                (id: 7, key: "native.set_global", pins: {"name": "not_heard", "value": 1.0}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (4, "then"), to: (5, "exec")),
                (from: (5, "Completed"), to: (6, "exec")),
                (from: (5, "Failed"), to: (7, "exec")),
            ],
        ),
    ],
)"#;

#[test]
fn a_despawned_entity_ends_its_waits_without_running_them() {
    const WAITER: &str = "graphs.Waiter";
    let (mut world, mut host, _dir) = setup("waiter", &[("Waiter", WAITER_GRAPH)]);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, WAITER).unwrap();
    for _ in 0..3 {
        host.update(&mut world, 0.1);
    }
    let suspended = host
        .with_graph_instance(&mut world, entity, WAITER, |_, instance| {
            instance.suspended()
        })
        .unwrap();
    assert_eq!(suspended, 2, "the delay and the wait for the event");
    assert!(host.despawn(&mut world, entity));
    for _ in 0..20 {
        host.update(&mut world, 0.1);
    }
    let globals = world
        .resource::<Globals>()
        .map(|g| g.0.clone())
        .unwrap_or_default();
    assert!(
        !globals.contains_key("after_delay")
            && !globals.contains_key("heard")
            && !globals.contains_key("not_heard"),
        "nothing after a wait ran: {globals:?}"
    );
}

/// Phase 37b: a graph takes the Rust module's `Stats` apart and builds it again, changes one
/// member and writes it back, and names `Mood` values.
const STATS_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "copy", type: "Stats"),
        (name: "mood_name", type: "string"),
        (name: "mood_back", type: "Mood"),
        (name: "parsed", type: "bool"),
        (name: "moods", type: "string"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "get.Inventory.stats"),
                (id: 3, key: "struct.Break.Stats"),
                (id: 4, key: "struct.Make.Stats"),
                (id: 5, key: "self.set.copy"),
                (id: 6, key: "set.Inventory.stats"),
                (id: 7, key: "struct.SetMembers.Stats", settings: {"members": ["level", "title"]}, pins: {"level": 5.0, "title": "Veteran"}),
                (id: 8, key: "self.set.mood_name"),
                (id: 9, key: "enum.ToString.Mood", pins: {"Value": "Sleepy"}),
                (id: 10, key: "self.set.mood_back"),
                (id: 11, key: "enum.FromString.Mood"),
                (id: 12, key: "self.set.parsed"),
                (id: 13, key: "flow.ForEachEnum.Mood"),
                (id: 14, key: "self.set.moods"),
                (id: 15, key: "string.Append"),
                (id: 16, key: "self.get.moods"),
                (id: 17, key: "enum.ToString.Mood"),
            ],
            links: [
                (from: (1, "then"), to: (5, "exec")),
                (from: (2, "Value"), to: (3, "Value")),
                (from: (3, "health"), to: (4, "health")),
                (from: (3, "level"), to: (4, "level")),
                (from: (3, "title"), to: (4, "title")),
                (from: (2, "Value.mood"), to: (4, "mood")),
                (from: (4, "Result"), to: (5, "Value")),
                (from: (5, "then"), to: (6, "exec")),
                (from: (2, "Value"), to: (7, "Value")),
                (from: (7, "Result"), to: (6, "Value")),
                (from: (6, "then"), to: (8, "exec")),
                (from: (9, "Result"), to: (8, "Value")),
                (from: (8, "then"), to: (10, "exec")),
                (from: (9, "Result"), to: (11, "Text")),
                (from: (11, "Result"), to: (10, "Value")),
                (from: (10, "then"), to: (12, "exec")),
                (from: (11, "Success"), to: (12, "Value")),
                (from: (12, "then"), to: (13, "exec")),
                (from: (13, "LoopBody"), to: (14, "exec")),
                (from: (16, "Value"), to: (15, "A")),
                (from: (13, "Element"), to: (17, "Value")),
                (from: (17, "Result"), to: (15, "B")),
                (from: (15, "Result"), to: (14, "Value")),
            ],
        ),
    ],
)
"#;

#[test]
fn graphs_round_trip_a_modules_structs_and_name_its_enums() {
    let (mut world, mut host, _dir) = setup("stats", &[("Stats", STATS_GRAPH)]);
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, INVENTORY).unwrap();
    let before = property(&host, &world, entity, INVENTORY, "stats");
    host.add_script(&mut world, entity, "graphs.Stats").unwrap();
    host.update(&mut world, 0.25);
    assert_eq!(
        property(&host, &world, entity, "graphs.Stats", "copy"),
        before,
        "Break then Make gives the struct back"
    );
    let PropertyValue::Struct(fields) = property(&host, &world, entity, INVENTORY, "stats") else {
        panic!("`stats` is a struct");
    };
    let PropertyValue::Struct(old) = &before else {
        panic!("`stats` is a struct");
    };
    let field = |fields: &[(String, PropertyValue)], name: &str| {
        fields.iter().find(|(n, _)| n == name).unwrap().1.clone()
    };
    assert_eq!(field(&fields, "level"), PropertyValue::I32(5));
    assert_eq!(
        field(&fields, "title"),
        PropertyValue::String("Veteran".into())
    );
    assert_eq!(field(&fields, "health"), field(old, "health"));
    assert_eq!(field(&fields, "mood"), field(old, "mood"));
    let get = |name: &str| property(&host, &world, entity, "graphs.Stats", name);
    assert_eq!(get("mood_name"), PropertyValue::String("Sleepy".into()));
    assert_eq!(get("mood_back"), PropertyValue::Enum(7));
    assert_eq!(get("parsed"), PropertyValue::Bool(true));
    assert_eq!(
        get("moods"),
        PropertyValue::String("CalmAngrySleepy".into())
    );
}

/// Phase 37e: a graph's timers live in a hidden, saved field, so what a save writes and a load
/// puts back carries them.
const TIMER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "rings", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "timer.Set", settings: {"event": "Ring"}, pins: {"Time": 0.5, "Looping": true}),
                (id: 3, key: "event.Custom", settings: {"name": "Ring"}),
                (id: 4, key: "self.set.rings"),
                (id: 5, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 6, key: "self.get.rings"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (3, "then"), to: (4, "exec")),
                (from: (6, "Value"), to: (5, "A")),
                (from: (5, "Result"), to: (4, "Value")),
            ],
        ),
    ],
)
"#;

#[test]
fn graph_timers_run_on_frames_and_travel_in_a_hidden_saved_field() {
    let (mut world, mut host, _dir) = setup("timers", &[("Bell", TIMER_GRAPH)]);
    let timers = host
        .fields("graphs.Bell")
        .into_iter()
        .find(|f| f.name == "__timers")
        .expect("the timer table is a field");
    assert!(
        timers
            .meta
            .flags
            .contains(ackee_reflect::FieldFlags::SAVE_GAME)
            && timers
                .meta
                .flags
                .contains(ackee_reflect::FieldFlags::HIDDEN),
        "{:?}",
        timers.meta.flags
    );
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "graphs.Bell").unwrap();
    for _ in 0..5 {
        host.update(&mut world, 0.25);
    }
    // BeginPlay set the timer on the first update; 1.0 s of frames since then rang it twice.
    assert_eq!(
        property(&host, &world, entity, "graphs.Bell", "rings"),
        PropertyValue::I32(2)
    );
    let saved = property(&host, &world, entity, "graphs.Bell", "__timers");
    let PropertyValue::Array(rows) = &saved else {
        panic!("{saved:?}")
    };
    assert_eq!(rows.len(), 1);

    // A second Bell loaded from that save rings on the same schedule as the first.
    let other = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, other, "graphs.Bell").unwrap();
    host.update(&mut world, 0.0);
    host.set_property(&mut world, other, "graphs.Bell", "__timers", saved)
        .unwrap();
    host.set_property(
        &mut world,
        other,
        "graphs.Bell",
        "rings",
        PropertyValue::I32(2),
    )
    .unwrap();
    for _ in 0..4 {
        host.update(&mut world, 0.25);
    }
    assert_eq!(
        property(&host, &world, entity, "graphs.Bell", "rings"),
        property(&host, &world, other, "graphs.Bell", "rings"),
    );
    assert_eq!(
        property(&host, &world, entity, "graphs.Bell", "rings"),
        PropertyValue::I32(4)
    );
}

/// Phase 37g: a module's `Types` asset declares a struct and an enum, and a component of the
/// same module keeps one in a replicated, saved variable, which reflection reads and writes
/// as it does a C++ or Rust module's.
const LOOT_TYPES: &str = include_str!("probe_graphs/Shared.graph.ron");

const CHEST: &str = include_str!("probe_graphs/Chest.graph.ron");

#[test]
fn a_types_asset_gives_its_module_structs_and_enums_reflection_sees() {
    let (mut world, mut host, _dir) = setup("types", &[("Shared", LOOT_TYPES), ("Chest", CHEST)]);
    let prize = host
        .fields("graphs.Chest")
        .into_iter()
        .find(|f| f.name == "prize")
        .unwrap();
    let ackee_reflect::TypeDesc::Struct(loot) = &prize.ty else {
        panic!("{:?}", prize.ty)
    };
    assert_eq!(loot.name, "Loot");
    assert!(
        prize
            .meta
            .flags
            .contains(ackee_reflect::FieldFlags::REPLICATED)
    );
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "graphs.Chest").unwrap();
    host.update(&mut world, 0.1);
    let fields = |count: i32, kind: i32| {
        PropertyValue::Struct(vec![
            ("count".into(), PropertyValue::I32(count)),
            ("kind".into(), PropertyValue::Enum(kind)),
        ])
    };
    assert_eq!(
        property(&host, &world, entity, "graphs.Chest", "prize"),
        fields(3, 5)
    );
    assert_eq!(
        property(&host, &world, entity, "graphs.Chest", "label"),
        PropertyValue::String("Rare".into())
    );
    // What a load or a replicated update writes, the graph reads.
    host.set_property(&mut world, entity, "graphs.Chest", "prize", fields(1, 0))
        .unwrap();
    host.update(&mut world, 0.1);
    assert_eq!(
        property(&host, &world, entity, "graphs.Chest", "label"),
        PropertyValue::String("Common".into())
    );
}
