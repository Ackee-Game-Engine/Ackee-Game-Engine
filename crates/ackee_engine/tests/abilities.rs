//! Phase 87b: abilities in a real headless run.
//!
//! A hero granted a dash by its scene pays the dash's stamina, is kept from dashing again by its
//! cooldown until the cooldown runs out, and runs the dash's tasks to the end, its cues played;
//! one that cannot pay is refused. A guard's behaviour tree uses an ability as a task. The same
//! run twice gives the same gameplay hash on every frame. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::abilities::{
    self, Blocked, ability_active, activate_ability, can_activate_ability, cues_of, ended_of,
};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::gameplay::attribute;
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::{App, Simulation};

const DASH: &str = r#"(
    tags: ["Ability.Dash"],
    cost: Some("effects/dash_cost.effect.ron"),
    cooldown: Some("effects/dash_cooldown.effect.ron"),
    required: "Status.Grounded",
    active_tags: ["State.Dashing"],
    tasks: [Cue("Cue.Dash.Trail"), Wait(0.25)],
    cues: [(cue: "Cue.Dash.Start"), (cue: "Cue.Dash.End", on: End)],
)"#;

const TREE: &str = r#"(
    version: 1,
    kind: Behaviour,
    tree: (
        id: 1,
        kind: sequence,
        children: [
            (id: 2, kind: task(ability("abilities/dash.ability.ron"))),
            (id: 3, kind: task(wait(2.0))),
        ],
    ),
)"#;

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/abilities")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["effects", "abilities", "ai", "saves"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    for (path, text) in [
        ("abilities/dash.ability.ron", DASH),
        (
            "effects/dash_cost.effect.ron",
            r#"(duration: Instant, modifiers: [(attribute: "stamina", value: -30.0)])"#,
        ),
        (
            "effects/dash_cooldown.effect.ron",
            r#"(duration: Timed(1.0), tags: ["Cooldown.Dash"])"#,
        ),
        ("ai/guard.behaviour.ron", TREE),
        (
            "level.ron",
            r#"(entities: [
                (name: Some("Camera"), camera: Some(())),
                (name: Some("Hero"), tags: Some(["Status.Grounded"]),
                 attributes: Some({"stamina": (base: 100.0, min: 0.0, max: 100.0)}),
                 abilities: Some(["abilities/dash.ability.ron"])),
                (name: Some("Guard"), tags: Some(["Status.Grounded"]),
                 attributes: Some({"stamina": (base: 100.0, min: 0.0, max: 100.0)}),
                 abilities: Some(["abilities/dash.ability.ron"]),
                 behaviour: Some((tree: "ai/guard.behaviour.ron"))),
            ])"#,
        ),
    ] {
        std::fs::write(dir.join(path), text).unwrap();
    }
    dir
}

fn find(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no {name}"))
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

const PATH: &str = "abilities/dash.ability.ron";

#[test]
fn an_ability_pays_its_cost_waits_out_its_cooldown_and_runs_its_tasks() {
    let dir = assets("activation");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let hero = find(sim.world(), "Hero");
    let world = sim.world_mut();
    assert_eq!(activate_ability(world, hero, PATH, false), Ok(1));
    assert_eq!(attribute(world, hero, "stamina"), Some(70.0), "the cost");
    assert!(ability_active(world, hero, PATH));
    assert!(ackee_engine::gameplay::has_tag(
        world,
        hero,
        "State.Dashing"
    ));
    assert_eq!(
        activate_ability(world, hero, PATH, false),
        Err(Blocked::Active)
    );
    // A quarter second later it has ended; the cooldown still holds for the rest of a second.
    for _ in 0..16 {
        sim.step().unwrap();
    }
    let world = sim.world_mut();
    assert!(!ability_active(world, hero, PATH));
    assert_eq!(
        can_activate_ability(world, hero, PATH),
        Err(Blocked::OnCooldown)
    );
    let cues: Vec<String> = cues_of(world, hero)
        .into_iter()
        .map(|c| c.key.cue)
        .collect();
    assert_eq!(cues, ["Cue.Dash.Start", "Cue.Dash.Trail", "Cue.Dash.End"]);
    assert!(ended_of(world, hero)[0].completed);
    for _ in 0..50 {
        sim.step().unwrap();
    }
    let world = sim.world_mut();
    assert_eq!(can_activate_ability(world, hero, PATH), Ok(()));
    activate_ability(world, hero, PATH, false).unwrap();
    for _ in 0..70 {
        sim.step().unwrap();
    }
    let world = sim.world_mut();
    activate_ability(world, hero, PATH, false).unwrap();
    assert_eq!(attribute(world, hero, "stamina"), Some(10.0));
    for _ in 0..70 {
        sim.step().unwrap();
    }
    assert_eq!(
        activate_ability(sim.world_mut(), hero, PATH, false),
        Err(Blocked::CannotAfford("stamina".into()))
    );
    // Without its tag it may not dash at all.
    let world = sim.world_mut();
    ackee_engine::gameplay::remove_tag(world, hero, "Status.Grounded");
    assert_eq!(
        can_activate_ability(world, hero, PATH),
        Err(Blocked::MissingTags)
    );
}

/// A behaviour tree's `ability` task activates the agent's ability and waits for it to end.
#[test]
fn a_behaviour_tree_runs_an_ability_as_a_task() {
    let dir = assets("tree");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let guard = find(sim.world(), "Guard");
    let mut dashed_at = None;
    for frame in 0..40 {
        sim.step().unwrap();
        if dashed_at.is_none() && ability_active(sim.world(), guard, PATH) {
            dashed_at = Some(frame);
        }
    }
    assert!(dashed_at.is_some(), "the tree dashed");
    let world = sim.world();
    assert_eq!(attribute(world, guard, "stamina"), Some(70.0));
    let ended = ended_of(world, guard);
    assert_eq!(ended.len(), 1);
    assert!(ended[0].completed);
    assert_eq!(
        ackee_engine::behaviour::running_branch(world, guard).last(),
        Some(&ackee_engine::graph::NodeId(3)),
        "on to the wait once the dash ended"
    );
}

/// The same activations on the same frames give the same gameplay state every frame.
#[test]
fn activations_replay_the_same() {
    let run = |name: &str| {
        let dir = assets(name);
        let mut sim = game(&dir);
        sim.step().unwrap();
        let hero = find(sim.world(), "Hero");
        let mut hashes = Vec::new();
        for frame in 0..240 {
            if frame % 40 == 3 {
                let _ = activate_ability(sim.world_mut(), hero, PATH, false);
            }
            sim.step().unwrap();
            hashes.push(ackee_engine::gameplay::hash(sim.world()));
        }
        let cues = abilities::cues_of(sim.world(), hero).len();
        (hashes, cues)
    };
    let (first, cues) = run("replay_a");
    assert!(cues >= 9, "{cues}");
    assert_eq!((first, cues), run("replay_b"));
}

/// ABI 1.51's `ability_cue_next`: gameplay reads each entity's cues from the engine's log once,
/// oldest first, and a peek does not take one.
#[test]
fn gameplay_reads_each_entitys_cues_once_in_order() {
    use ackee_engine::abilities::next_cue;
    let dir = assets("cue_reading");
    let mut sim = game(&dir);
    sim.step().unwrap();
    let hero = find(sim.world(), "Hero");
    let guard = find(sim.world(), "Guard");
    assert!(
        next_cue(sim.world_mut(), hero, true).is_none(),
        "nothing played yet"
    );
    activate_ability(sim.world_mut(), hero, PATH, false).unwrap();
    for _ in 0..20 {
        sim.step().unwrap();
    }
    let world = sim.world_mut();
    let peeked = next_cue(world, hero, false).unwrap();
    assert_eq!(peeked.key.cue, "Cue.Dash.Start");
    assert_eq!(peeked.key.serial, 1);
    assert_eq!(peeked.key.ability, PATH);
    let mut read = Vec::new();
    while let Some(cue) = next_cue(world, hero, true) {
        read.push(cue.key.cue);
    }
    assert_eq!(read, ["Cue.Dash.Start", "Cue.Dash.Trail", "Cue.Dash.End"]);
    assert!(next_cue(world, hero, true).is_none(), "each is read once");
    // The guard's tree dashed too: its cues are its own, read from its own place.
    let guards: Vec<String> = std::iter::from_fn(|| next_cue(world, guard, true))
        .map(|c| c.key.cue)
        .collect();
    assert_eq!(guards.first().map(String::as_str), Some("Cue.Dash.Start"));
    assert!(guards.iter().all(|c| c.starts_with("Cue.Dash.")));
}
