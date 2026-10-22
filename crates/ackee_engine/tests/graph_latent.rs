//! Phase 36c: latent engine nodes in a real headless run.
//!
//! - Graphs on four entities preload four assets (one of them missing) and write down the order
//!   their preloads completed in. The suspended runs resume in the order they suspended, so the
//!   order is the same at one worker thread and at four: each test is its own process under
//!   nextest, so each configures the pool before anything starts it, and both must see the
//!   order below.
//! - A graph preloads a prefab and spawns it once the preload completes: two runs of the same
//!   recording report the same, to the byte, and the prefab is in the report.
//! - A graph on a character waits for its animation graph's footstep
//!   (`wait_for_animation_event`) and goes on when the clip passes it, on the tick it does.

mod support;

use std::path::{Path, PathBuf};

use ackee_engine::platform::InputRecording;

/// Preloads its `asset`; once it completes, counts it in the `done` global and writes the count
/// into the global named by its `label`. A failed preload writes -1 there.
const LOADER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "asset", type: "asset"),
        (name: "label", type: "string"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "native.preload"),
                (id: 3, key: "self.get.asset"),
                (id: 4, key: "native.global", pins: {"name": "done"}),
                (id: 5, key: "math.Add.f64", pins: {"B": 1.0}),
                (id: 6, key: "native.set_global", pins: {"name": "done"}),
                (id: 7, key: "native.set_global"),
                (id: 8, key: "self.get.label"),
                (id: 9, key: "native.global", pins: {"name": "done"}),
                (id: 10, key: "native.set_global", pins: {"value": -1.0}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (3, "Value"), to: (2, "path")),
                (from: (2, "Completed"), to: (6, "exec")),
                (from: (4, "Result"), to: (5, "A")),
                (from: (5, "Result"), to: (6, "value")),
                (from: (6, "then"), to: (7, "exec")),
                (from: (8, "Value"), to: (7, "name")),
                (from: (9, "Result"), to: (7, "value")),
                (from: (2, "Failed"), to: (10, "exec")),
                (from: (8, "Value"), to: (10, "name")),
            ],
        ),
    ],
)"#;

/// Preloads the walker's prefab and spawns it once the preload completes.
const SPAWNER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "native.preload", pins: {"path": "prefabs/walker.ron"}),
                (id: 3, key: "native.spawn_prefab", pins: {"path": "prefabs/walker.ron", "position": [1.0, 0.0, 2.0]}),
                (id: 4, key: "native.set_global", pins: {"name": "spawned", "value": 1.0}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "Completed"), to: (3, "exec")),
                (from: (3, "then"), to: (4, "exec")),
            ],
        ),
    ],
)"#;

const PREFAB: &str = r#"(
    name: Some("Walker"),
    mesh: Some(Gltf("models/robot.gltf")),
    animator: Some((clip: Some("Walk"), looping: true, playing: true)),
)"#;

/// The assets, the graphs and a level with `entities`.
fn assets(name: &str, entities: &str) -> (PathBuf, PathBuf) {
    let dir = support::scratch("graph_latent", name);
    let repository = support::root();
    for sub in ["models", "textures", "prefabs", "graphs", "saves"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    for (from, to) in [
        ("samples/demo_assets/models/robot.gltf", "models/robot.gltf"),
        ("samples/demo_assets/models/cube.gltf", "models/cube.gltf"),
        ("samples/demo_assets/textures/grid.png", "textures/grid.png"),
    ] {
        std::fs::copy(repository.join(from), dir.join(to)).unwrap();
    }
    std::fs::write(dir.join("prefabs/walker.ron"), PREFAB).unwrap();
    std::fs::write(dir.join("graphs/Loader.graph.ron"), LOADER_GRAPH).unwrap();
    std::fs::write(dir.join("graphs/Spawner.graph.ron"), SPAWNER_GRAPH).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        format!("(entities: [(name: Some(\"Camera\"), camera: Some(())), {entities}])"),
    )
    .unwrap();
    let graphs = dir.join("graphs");
    (dir, graphs)
}

fn simulate(dir: &Path, graphs: &Path, frames: u64) -> ackee_engine::game::GameReport {
    support::simulate_scene(
        None,
        &[("loading".to_owned(), graphs.to_owned())],
        &dir.join("level.ron"),
        None,
        InputRecording::default(),
        frames,
        &dir.join("saves"),
    )
}

fn loaders() -> String {
    [
        ("A", "models/robot.gltf"),
        ("B", "textures/grid.png"),
        ("C", "prefabs/walker.ron"),
        ("D", "models/missing.gltf"),
        ("E", "models/cube.gltf"),
    ]
    .iter()
    .map(|(label, asset)| {
        format!(
            "(name: Some(\"{label}\"), components: [(type: \"loading.Loader\", properties: {{\"asset\": \"{asset}\", \"label\": \"{label}\"}})])"
        )
    })
    .collect::<Vec<_>>()
    .join(", ")
}

/// The order the preloads completed in, as the globals hold it.
fn completion_order(threads: usize) -> Vec<(String, f64)> {
    let _ = ackee_engine::core::tasks::configure(threads);
    let (dir, graphs) = assets(&format!("order_{threads}"), &loaders());
    let report = simulate(&dir, &graphs, 30);
    ["A", "B", "C", "D", "E", "done"]
        .iter()
        .map(|name| {
            let value = report.globals.get(*name).copied().unwrap_or(0.0);
            ((*name).to_owned(), value)
        })
        .collect()
}

/// The order: the scene's order, as the runs suspended, with the missing asset failed.
fn expected_order() -> Vec<(String, f64)> {
    [
        ("A", 1.0),
        ("B", 2.0),
        ("C", 3.0),
        ("D", -1.0),
        ("E", 4.0),
        ("done", 4.0),
    ]
    .iter()
    .map(|(name, value)| ((*name).to_owned(), *value))
    .collect()
}

#[test]
fn latent_completions_keep_their_order_on_one_thread() {
    assert_eq!(completion_order(1), expected_order());
}

#[test]
fn latent_completions_keep_their_order_on_four_threads() {
    assert_eq!(completion_order(4), expected_order());
}

#[test]
fn a_replay_that_preloads_repeats_to_the_byte() {
    let spawner = r#"(name: Some("Spawner"), components: [(type: "loading.Spawner")])"#;
    let run = |name: &str| {
        let (dir, graphs) = assets(name, spawner);
        simulate(&dir, &graphs, 90).to_json()
    };
    let first = run("replay_first");
    assert!(
        first.contains("\"spawned\": 1"),
        "the preload completed and the prefab was spawned: {first}"
    );
    assert!(first.contains("\"Walker\""), "{first}");
    assert_eq!(first, run("replay_second"), "the two runs report the same");
}

/// Waits for the character's `Footstep`, then writes down the frame it heard it on.
const LISTENER_GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "native.wait_for_animation_event", pins: {"name": "Footstep"}),
                (id: 3, key: "native.set_global", pins: {"name": "heard", "value": 1.0}),
                (id: 4, key: "native.set_global", pins: {"name": "missed", "value": 1.0}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "Completed"), to: (3, "exec")),
                (from: (2, "Failed"), to: (4, "exec")),
            ],
        ),
    ],
)"#;

/// One clip, looping.
const MARCH_GRAPH: &str = r#"(
    version: 1,
    kind: Animation,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Evaluate", pos: (0.0, 0.0)),
                (id: 2, key: "anim.Clip", pos: (240.0, 120.0), pins: {"Clip": "March"}),
                (id: 3, key: "anim.Output", pos: (600.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (2, "Pose"), to: (3, "Pose")),
            ],
        ),
    ],
)
"#;

#[test]
fn a_graph_waits_for_its_characters_footstep() {
    use ackee_engine::asset::animation::{AnimationClip, Channel, Keyframes};
    use ackee_engine::asset::export_glb;
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
    use ackee_engine::core::math::Quat;

    let hero = r#"(name: Some("Hero"), character: Some((asset: "hero.character.ron")), components: [(type: "loading.Listener")])"#;
    let (dir, graphs) = assets("footstep", hero);
    std::fs::write(graphs.join("Listener.graph.ron"), LISTENER_GRAPH).unwrap();
    let mut model = test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    });
    let skeleton = model.skeleton.clone().expect("the figure is skinned");
    let leg = skeleton.joint_index("leftUpperLeg").expect("a leg");
    model.animations.push(AnimationClip {
        name: "March".into(),
        duration: 1.0,
        channels: vec![Channel {
            joint: leg,
            times: vec![0.0, 1.0],
            values: Keyframes::Rotation(vec![Quat::IDENTITY, Quat::from_rotation_x(0.5)]),
            step: false,
        }],
        morph_channels: Vec::new(),
    });
    std::fs::write(dir.join("models/human.glb"), export_glb(&model)).unwrap();
    std::fs::write(dir.join("hero.animgraph.ron"), MARCH_GRAPH).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        "(model: \"models/human.glb\", animation_graph: Some(\"hero.animgraph.ron\"), \
         events: {\"March\": [(time: 0.5, name: \"Footstep\")]})",
    )
    .unwrap();
    // Before the clip has played half a second, nothing is heard; a little after, it is.
    let early = simulate(&dir, &graphs, 20);
    assert!(!early.globals.contains_key("heard"), "{:?}", early.globals);
    let late = simulate(&dir, &graphs, 45);
    assert_eq!(late.globals.get("heard"), Some(&1.0), "{:?}", late.globals);
    assert!(!late.globals.contains_key("missed"));
}
