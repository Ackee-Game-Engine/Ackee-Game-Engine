//! Building tools and players' content (ABI 1.64, ADR 0165) in whole games: the sample's course is
//! built, run, shared and built again, and gates time and order those that pass them.

mod support;

use ackee_engine::game::{
    GameAssets, GamePlugin, InputReplay, SaveSettings, capture_scene, spawn_scene,
};
use ackee_engine::platform::InputRecording;
use ackee_engine::prelude::*;
use ackee_engine::scene::save_slot;
use ackee_engine::{App, Simulation};
use ackee_script_host::{GateData, SnapPoints};

fn game(test: &str) -> Simulation {
    let scene = support::root().join("samples/building_assets/level.ron");
    let mut app = App::new();
    app.load_module(support::rust_module("building_rust"))
        .unwrap_or_else(|e| panic!("{e}"));
    app.world_mut().insert_resource(SaveSettings {
        version: 1,
        world_edits: false,
    });
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: scene.parent().unwrap().to_owned(),
            scene,
            save_dir: support::scratch("building", test),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut()
        .insert_resource(InputReplay(InputRecording::default()));
    app.into_simulation().unwrap()
}

fn run(simulation: &mut Simulation, frames: u32) {
    for _ in 0..frames {
        simulation.step().unwrap();
    }
}

fn globals(world: &World) -> std::collections::BTreeMap<String, f64> {
    let globals = world.resource::<ackee_engine::scene::Globals>().unwrap();
    (globals.0.iter())
        .map(|(k, v)| (k.to_string(), *v))
        .collect()
}

fn gates(world: &World) -> Vec<GateData> {
    let mut all: Vec<_> = world.query_ref::<&GateData>().copied().collect();
    all.sort_by_key(|gate| gate.order);
    all
}

#[test]
fn a_course_is_built_shared_and_built_again() {
    let mut game = game("course");
    run(&mut game, 600);
    let world = game.world();
    let all = globals(world);
    // 4 gates, 5 blocks, 8 fences and some stones.
    assert!(all["parts"] >= 22.0, "{all:?}");
    assert_eq!(all["blocked"], 1.0, "a block stands there");
    assert_eq!(
        all["joined"], 7.0,
        "each fence but the first to the one before"
    );
    assert_eq!(
        (all["problems"], all["refused"]),
        (1.0, 1.0),
        "a wall has no gates"
    );
    assert_eq!(all["shared"], 2.0);

    // All of it stands again 36 metres on, the gates with the places the game gave them.
    let gates = gates(world);
    let orders: Vec<u32> = gates.iter().map(|gate| gate.order).collect();
    assert_eq!(orders, [0, 0, 1, 1, 2, 2, 3, 3]);
    let mut places: Vec<(i32, i32)> = (world.query_ref::<(Entity, &SnapPoints)>())
        .map(|(entity, _)| {
            let at = ackee_engine::scene::hierarchy::world_transform(world, entity).unwrap();
            let round = |v: f32| (v * 100.0).round() as i32;
            (round(at.translation.x), round(at.translation.z))
        })
        .collect();
    places.sort_unstable();
    assert_eq!(places.len(), 16);
    let (first, second) = places.split_at(8);
    let moved: Vec<(i32, i32)> = first.iter().map(|(x, z)| (x + 3600, *z)).collect();
    assert_eq!(moved, second);

    // The runner passed the first four in order, round after round, and the rule heard of each.
    assert!(
        all["rounds"] >= 2.0 && all["rounds"] == all["rounds_heard"],
        "{all:?}"
    );
    let passed: u32 = gates.iter().map(|gate| gate.passes).sum();
    assert_eq!(f64::from(passed), all["passes"]);
    // The course is about 84 metres at 30 a second, in whole half metres.
    assert!((2.0..3.5).contains(&all["best"]), "{}", all["best"]);
}

#[test]
fn a_save_keeps_the_gates_and_who_came_how_far() {
    let mut game = game("save");
    run(&mut game, 400);
    let world = game.world();
    let slot = save_slot::slot_path(&support::scratch("building", "slot"), "game");
    save_slot::write(&slot, &capture_scene(world), 1).unwrap();
    let scene = save_slot::load(&slot).unwrap().scene;
    let mut back = World::new();
    let assets = support::root().join("samples/building_assets");
    spawn_scene(&mut back, &scene, &assets).unwrap();
    let counted = |world: &World| {
        (gates(world).iter())
            .map(|g| (g.group, g.order, g.flags, g.half_extents.to_array()))
            .collect::<Vec<_>>()
    };
    assert_eq!(counted(world), counted(&back));
    assert_eq!(back.query_ref::<&SnapPoints>().count(), 16);
    let progress = |scene: &ackee_engine::scene::format::SceneFile| {
        (scene.entities.iter())
            .flat_map(|entity| entity.gate_progress.clone())
            .flatten()
            .collect::<Vec<_>>()
    };
    let before = progress(&scene);
    assert_eq!(before.len(), 1, "the runner, in one group");
    assert!(before[0].rounds >= 1);
    assert_eq!(progress(&capture_scene(&back)), before);
}

#[test]
fn a_replay_passes_the_same_gates_at_the_same_times() {
    let told = |test: &str| {
        let mut game = game(test);
        run(&mut game, 500);
        globals(game.world())
    };
    assert_eq!(told("replay-a"), told("replay-b"));
}
