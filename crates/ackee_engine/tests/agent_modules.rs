//! Phase 45b: one blackboard, every language, the same step.
//!
//! An agent carries a C++ component that writes its `alarm` key each fixed step, a Rust
//! component that reads it, and a behaviour graph whose decorator checks it and whose task
//! copies it to another key. All three see the value of the step they run in. C++ is skipped
//! when CMake is unavailable, unless `ACKEE_REQUIRE_CPP=1`.

mod support;

use ackee_engine::blackboard::{BlackboardValue, blackboard_get};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::reflect::PropertyValue;

const TREE: &str = r#"(
    version: 1,
    kind: Behaviour,
    functions: [
        (
            name: "Raised",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.blackboard_is_set", pos: (160.0, 120.0), pins: {"key": "alarm"}),
                (id: 3, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Result"), to: (3, "Result")),
            ],
        ),
        (
            name: "Copy",
            outputs: [(name: "Result", type: "bool")],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.blackboard_int", pos: (160.0, 120.0), pins: {"key": "alarm"}),
                (id: 3, key: "native.set_blackboard_int", pos: (320.0, 0.0), pins: {"key": "copied"}),
                (id: 4, key: "function.Return", pos: (560.0, 0.0), pins: {"Result": true}),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Result"), to: (3, "value")),
                (from: (3, "then"), to: (4, "exec")),
            ],
        ),
    ],
    tree: (id: 1, kind: task(function("Copy")), decorators: [condition(function: "Raised")]),
)"#;

#[test]
fn a_key_written_from_cpp_is_read_the_same_step_by_rust_and_a_graph() {
    let Some(cpp) = support::cpp_module_from(
        &support::root().join("crates/ackee_script_host/test_modules/probe_cpp"),
        "cpp",
        "probe_cpp20",
    ) else {
        return;
    };
    let rust = support::rust_module("probe_rust");
    let dir = support::scratch("agent_modules", "same_step");
    std::fs::create_dir_all(dir.join("ai")).unwrap();
    std::fs::write(dir.join("ai/copy.behaviour.ron"), TREE).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
            (name: Some("Camera"), camera: Some(())),
            (name: Some("Agent"),
             blackboard: Some((keys: [(name: "alarm", type: Int), (name: "copied", type: Int)])),
             behaviour: Some((tree: "ai/copy.behaviour.ron")),
             components: [(type: "probe_cpp20.CppAlarmWriter"), (type: "probe_rust.AlarmReader")]),
        ])"#,
    )
    .unwrap();
    // The C++ module first: its components run first in each step's scripts.
    let mut app = App::new();
    app.load_module(&cpp).unwrap();
    app.load_module(&rust).unwrap();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().unwrap();
    let mut checked = 0;
    for _ in 0..20 {
        sim.step().unwrap();
        let world = sim.world();
        let agent = support::named(world, "Agent");
        let host = world.resource::<ScriptHost>().unwrap();
        let property = |ty: &str, name: &str| match host.get_property(world, agent, ty, name) {
            Some(PropertyValue::I32(v)) => v,
            other => panic!("{ty}.{name}: {other:?}"),
        };
        let written = property("probe_cpp20.CppAlarmWriter", "ticks");
        if written == 0 {
            continue;
        }
        assert_eq!(
            property("probe_rust.AlarmReader", "seen"),
            written,
            "Rust read what C++ wrote this step"
        );
        assert_eq!(
            blackboard_get(world, agent, "copied"),
            Some(BlackboardValue::Int(written)),
            "the graph's decorator let it in and its task copied this step's value"
        );
        checked += 1;
    }
    assert!(checked >= 15, "{checked} steps checked");
}
