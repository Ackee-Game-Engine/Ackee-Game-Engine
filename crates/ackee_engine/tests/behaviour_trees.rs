//! Phase 45a: behaviour trees on agents, in a real headless run.
//!
//! A guard walks home over a baked navigation mesh with the latent `move_to` until an alarm on
//! its blackboard pulls it into a higher-priority branch that shouts and waits. The run is
//! made twice with the same alarms and must run the same branches on the same ticks; the
//! alarm's observer aborts the walk while it runs, which stops the guard where it is and does
//! not run the walk's completion. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::behaviour::{BranchChange, branch_trace, running_branch};
use ackee_engine::blackboard::{BlackboardValue, blackboard_get, blackboard_set};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::graph::NodeId;
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

const TREE: &str = r#"(
    version: 1,
    kind: Behaviour,
    functions: [
        (
            name: "Arrived",
            inputs: [(name: "Succeeded", type: "bool")],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.set_blackboard_bool", pos: (200.0, 0.0), pins: {"key": "arrived"}),
                (id: 3, key: "function.Return", pos: (400.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "Succeeded"), to: (2, "value")),
                (from: (2, "then"), to: (3, "exec")),
            ],
        ),
        (
            name: "Shout",
            outputs: [(name: "Result", type: "bool")],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.set_blackboard_bool", pos: (200.0, 0.0), pins: {"key": "shouted", "value": true}),
                (id: 3, key: "function.Return", pos: (400.0, 0.0), pins: {"Result": true}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "exec")),
            ],
        ),
        (
            name: "Calm",
            outputs: [(name: "Result", type: "bool")],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry", pos: (0.0, 0.0)),
                (id: 2, key: "native.blackboard_bool", pos: (160.0, 120.0), pins: {"key": "alarm"}),
                (id: 3, key: "logic.Not", pos: (320.0, 120.0)),
                (id: 4, key: "function.Return", pos: (480.0, 0.0)),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (2, "Result"), to: (3, "Value")),
                (from: (3, "Result"), to: (4, "Result")),
            ],
        ),
    ],
    tree: (
        id: 1,
        kind: selector,
        children: [
            (
                id: 2,
                name: "Alarm",
                kind: sequence,
                decorators: [observer(key: "alarm", aborts: lower)],
                children: [
                    (id: 3, kind: task(function("Shout"))),
                    (id: 4, kind: task(wait(0.5))),
                ],
            ),
            (
                id: 5,
                name: "Go home",
                kind: task(latent(function: "move_to", args: {"goal": key("home"), "speed": value(3.0), "acceptance": value(0.3)})),
                decorators: [condition(function: "Calm")],
                completed: "Arrived",
            ),
        ],
    ),
)"#;

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/behaviour_trees")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ai")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("ai/guard.behaviour.ron"), TREE).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(
            environment: (
                navigation: Some((
                    agents: [(name: "guard", radius: 0.4, height: 1.8, step_height: 0.4)],
                    bounds: Some((min: (-12.0, -1.0, -12.0), max: (12.0, 5.0, 12.0))),
                    tile_size: 32,
                )),
            ),
            entities: [
                (id: Some(1), name: Some("Camera"), camera: Some(())),
                (id: Some(2), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
                 collider: Some((shape: Cuboid(half_extents: (12.0, 0.5, 12.0))))),
                (id: Some(3), name: Some("Guard"), transform: (translation: (-6.0, 0.95, 0.0)),
                 collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4))),
                 character_controller: Some((step_height: 0.35, max_slope_degrees: 50.0, snap_to_ground: 0.3)),
                 blackboard: Some((keys: [
                     (name: "alarm", type: Bool),
                     (name: "shouted", type: Bool),
                     (name: "arrived", type: Bool),
                     (name: "home", type: Vector, default: Some((6.0, 0.0, 0.0))),
                 ])),
                 behaviour: Some((tree: "ai/guard.behaviour.ron"))),
            ],
        )"#,
    )
    .unwrap();
    dir
}

fn run(dir: &Path) -> Simulation {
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
    app.into_simulation().expect("the scene starts")
}

fn guard(world: &World) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, name)| name.0 == "Guard")
        .map(|(e, _)| e)
        .expect("the guard")
}

fn ids(list: &[u32]) -> Vec<NodeId> {
    list.iter().map(|&i| NodeId(i)).collect()
}

/// One frame of a run: the running branch and where the guard is.
#[derive(Debug, Clone, PartialEq)]
struct Frame {
    branch: Vec<NodeId>,
    x: f32,
    arrived: bool,
}

/// The guard's run with alarms raised and lowered on the given frames.
fn play(name: &str, alarms: &[(usize, bool)], frames: usize) -> (Vec<Frame>, Vec<BranchChange>) {
    let dir = assets(name);
    let mut sim = run(&dir);
    let mut out = Vec::new();
    for f in 0..frames {
        let world = sim.world_mut();
        let guard = guard(world);
        if let Some((_, on)) = alarms.iter().find(|(at, _)| *at == f) {
            assert!(blackboard_set(
                world,
                guard,
                "alarm",
                BlackboardValue::Bool(*on)
            ));
        }
        sim.step().unwrap();
        let world = sim.world();
        out.push(Frame {
            branch: running_branch(world, guard),
            x: world.get::<Transform>(guard).unwrap().translation.x,
            arrived: blackboard_get(world, guard, "arrived") == Some(BlackboardValue::Bool(true)),
        });
    }
    let trace = branch_trace(sim.world(), guard(sim.world()));
    (out, trace)
}

#[test]
fn a_tree_runs_the_same_branches_on_the_same_ticks_in_a_replay() {
    let alarms = [(40, true), (80, false)];
    let (first, first_trace) = play("first", &alarms, 160);
    let (second, second_trace) = play("second", &alarms, 160);
    assert_eq!(first, second, "the replay ran differently");
    assert_eq!(first_trace, second_trace);
    assert!(
        first_trace.len() >= 4,
        "the branch changed as the alarms came and went: {first_trace:?}"
    );
    // Walking home, then shouting and waiting while the alarm is up, then home again.
    assert_eq!(first[10].branch, ids(&[1, 5]));
    assert!(
        first[60].branch == ids(&[1, 2, 4]),
        "{:?}",
        first[60].branch
    );
    // The alarm's observer aborts lower branches only, so the wait in progress when the alarm
    // drops finishes before the guard goes home again.
    assert_eq!(first[130].branch, ids(&[1, 5]));
}

#[test]
fn an_observer_abort_ends_a_running_latent_task_without_its_completion() {
    let (frames, _) = play("abort", &[(20, true)], 90);
    // Walking before the alarm.
    assert!(frames[19].x > frames[5].x + 0.5, "the guard walked home");
    assert_eq!(frames[19].branch, ids(&[1, 5]));
    // The alarm's observer takes over on the step it is raised: the walk is cancelled where it
    // was and its completion never runs.
    assert!(
        frames[20].branch.starts_with(&ids(&[1, 2])),
        "{:?}",
        frames[20].branch
    );
    let stopped = frames[20].x;
    for frame in &frames[21..] {
        assert!(
            (frame.x - stopped).abs() < 1e-4,
            "the cancelled walk moved the guard"
        );
        assert!(!frame.arrived, "the aborted walk ran its completion");
    }
}

#[test]
fn a_walk_that_finishes_runs_its_completion() {
    let (frames, _) = play("arrive", &[], 300);
    let arrived = frames
        .iter()
        .position(|f| f.arrived)
        .expect("the guard got home");
    assert!(
        (frames[arrived].x - 6.0).abs() < 0.6,
        "home is at x 6: {}",
        frames[arrived].x
    );
}

/// Phase 54a: a tree whose branches are gated on gameplay tags, the agent's own and those of
/// the target its blackboard holds.
const TAGGED_TREE: &str = r#"(
    version: 1,
    kind: Behaviour,
    tree: (
        id: 1,
        kind: selector,
        children: [
            (id: 2, name: "Flee", kind: task(external("flee")),
             decorators: [tags(query: "Status.Burning", aborts: lower)]),
            (id: 3, name: "Hunt", kind: task(external("hunt")),
             decorators: [tags(of: key("target"), query: "Prey, !Status.Dead", aborts: both)]),
            (id: 4, name: "Idle", kind: task(external("idle"))),
        ],
    ),
)"#;

fn tagged_assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/behaviour_trees")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ai")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("ai/hound.behaviour.ron"), TAGGED_TREE).unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(
            entities: [
                (id: Some(1), name: Some("Camera"), camera: Some(())),
                (id: Some(2), name: Some("Guard"), tags: Some(["Team.Red"]),
                 blackboard: Some((keys: [(name: "target", type: Entity)])),
                 behaviour: Some((tree: "ai/hound.behaviour.ron"))),
                (id: Some(3), name: Some("Deer"), tags: Some(["Prey.Deer"]),
                 transform: (translation: (4.0, 0.0, 0.0))),
            ],
        )"#,
    )
    .unwrap();
    dir
}

/// The hound's running branch each frame, with the target, its death and the agent's own
/// burning set on the given frames.
fn hunt(name: &str) -> Vec<Vec<NodeId>> {
    use ackee_engine::gameplay::add_tag;
    let dir = tagged_assets(name);
    let mut sim = run(&dir);
    let mut out = Vec::new();
    for f in 0..50 {
        let world = sim.world_mut();
        let hound = guard(world);
        let deer = world
            .query_ref::<(Entity, &Name)>()
            .find(|(_, name)| name.0 == "Deer")
            .map(|(e, _)| e)
            .unwrap();
        match f {
            10 => assert!(blackboard_set(
                world,
                hound,
                "target",
                BlackboardValue::Entity(deer.to_bits())
            )),
            20 => assert!(add_tag(world, deer, "Status.Dead")),
            30 => assert!(add_tag(world, hound, "Status.Burning")),
            _ => {}
        }
        sim.step().unwrap();
        out.push(running_branch(sim.world(), guard(sim.world())));
    }
    out
}

#[test]
fn tag_conditions_gate_branches_on_the_agent_and_its_target() {
    let first = hunt("tags_first");
    assert_eq!(first, hunt("tags_second"), "the replay ran differently");
    // Idle with no target; hunting once a living deer is the target (its `Prey.Deer` is under
    // `Prey`), the idle branch aborted; idle again once the deer is dead (the hunt's own
    // abort); fleeing once the hound itself burns, whatever it was doing.
    assert_eq!(first[5], ids(&[1, 4]));
    assert_eq!(first[15], ids(&[1, 3]));
    assert_eq!(first[25], ids(&[1, 4]));
    assert_eq!(first[35], ids(&[1, 2]));
    // Each change takes on the step it was made.
    assert_eq!(first[10], ids(&[1, 3]));
    assert_eq!(first[20], ids(&[1, 4]));
    assert_eq!(first[30], ids(&[1, 2]));
}
