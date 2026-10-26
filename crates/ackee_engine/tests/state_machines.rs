//! Phase 87a: state graphs on entities, in a real headless run.
//!
//! A door is a state graph: closed until its blackboard key `knock` is set (by any gameplay
//! language; the machine consumes it), open for a second, then closed again; an event sent by
//! the engine locks it. Its functions write globals through the script host, as a behaviour
//! tree's do. The debugger's state and trace are read headless, and two runs change state on
//! the same ticks. The twins in Rust and C++ are the sentry sample's parity row. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::blackboard::{BlackboardValue, blackboard_get, blackboard_set};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::graph::state_graph::ChangeReason;
use ackee_engine::prelude::*;
use ackee_engine::scene::{Globals, Name};
use ackee_engine::state_machines::{current_state, send_event, state_trace};
use ackee_engine::{App, Simulation};

const DOOR: &str = r#"(
    version: 1,
    kind: StateMachine,
    machine: Some((
        entry: "Closed",
        states: [
            (name: "Closed", enter: "Shut"),
            (name: "Open", enter: "Opened"),
            (name: "Locked"),
        ],
        transitions: [
            (from: "Closed", to: "Open", on: "knock"),
            (from: "Open", to: "Closed", after: Some(1.0)),
            (from: "*", to: "Locked", on: "lock", priority: 5),
        ],
        events: [(event: "knock", source: Key("knock"))],
    )),
    functions: [
        (
            name: "Opened",
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.global", pos: (200.0, 160.0), pins: {"name": "opened"}),
                (id: 3, key: "math.Add.f64", pos: (400.0, 160.0), pins: {"B": 1.0}),
                (id: 4, key: "native.set_global", pos: (600.0, 0.0), pins: {"name": "opened"}),
                (id: 5, key: "function.Return", pos: (800.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Result"), to: (3, "A")),
                (from: (3, "Result"), to: (4, "value")),
                (from: (4, "then"), to: (5, "exec")),
            ],
        ),
        (
            name: "Shut",
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.set_global", pos: (200.0, 0.0), pins: {"name": "shut", "value": 1.0}),
                (id: 3, key: "function.Return", pos: (400.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "exec")),
            ],
        ),
    ],
)"#;

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/state_machines")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ai")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("ai/door.states.ron"), DOOR).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(globals: {"opened": 0.0, "shut": 0.0}, entities: [
            (name: Some("Camera"), camera: Some(())),
            (name: Some("Door"), blackboard: Some((keys: [(name: "knock", type: Bool)])),
             state_machine: Some((machine: "ai/door.states.ron"))),
        ])"#,
    )
    .unwrap();
    dir
}

fn game(dir: &Path) -> Simulation {
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.to_owned(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().unwrap()
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap()
}

fn global(world: &World, name: &str) -> f64 {
    world.resource::<Globals>().unwrap().0[name]
}

/// One run: the state on every frame, and the trace at the end.
/// The state on every frame, and the trace's (tick, state, reason) at the end.
type Run = (Vec<Option<String>>, Vec<(u64, String, ChangeReason)>);

fn run(name: &str) -> Run {
    let dir = assets(name);
    let mut sim = game(&dir);
    let mut states = Vec::new();
    for frame in 0..200 {
        let door = find(sim.world(), "Door");
        match frame {
            10 | 100 => {
                blackboard_set(sim.world_mut(), door, "knock", BlackboardValue::Bool(true));
            }
            150 => assert!(send_event(sim.world_mut(), door, "lock")),
            _ => {}
        }
        sim.step().unwrap();
        states.push(current_state(sim.world(), door));
        if frame == 10 || frame == 100 {
            assert_eq!(
                blackboard_get(sim.world(), door, "knock"),
                Some(BlackboardValue::Bool(false)),
                "the machine took the knock"
            );
        }
    }
    let world = sim.world();
    let door = find(world, "Door");
    assert_eq!(global(world, "opened"), 2.0);
    assert_eq!(global(world, "shut"), 1.0);
    let trace = state_trace(world, door)
        .into_iter()
        .map(|c| (c.tick, c.to, c.reason))
        .collect();
    (states, trace)
}

#[test]
fn a_state_graph_hears_its_keys_and_events_and_its_state_is_read_headless() {
    let (states, trace) = run("a");
    assert_eq!(states[5].as_deref(), Some("Closed"));
    assert_eq!(states[11].as_deref(), Some("Open"));
    assert_eq!(states[80].as_deref(), Some("Closed"), "a second later");
    assert_eq!(states[199].as_deref(), Some("Locked"));
    let reasons: Vec<&ChangeReason> = trace.iter().map(|(_, _, r)| r).collect();
    assert_eq!(
        reasons,
        [
            &ChangeReason::Entry,
            &ChangeReason::Event("knock".into()),
            &ChangeReason::Timer,
            &ChangeReason::Event("knock".into()),
            &ChangeReason::Event("lock".into()),
        ]
    );
    assert_eq!((states, trace), run("b"), "the same ticks every run");
}
