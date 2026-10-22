//! Additive scenes (Phase 43a) in a headless run: a scene added beside the main one keeps its
//! ids apart from the main scene's (both have an entity 1 and 2), its references find its own
//! entities, a save records it and a load brings it back, and removing it leaves the world as it
//! was before it came -- entities, ids, physics bodies and globals.

use std::path::PathBuf;

use ackee_ecs::World;
use ackee_engine::added_scenes::{add_scene, entities_of, remove_scene};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::{App, Simulation};
use ackee_scene::ids::{NAMESPACE_SHIFT, entity_for_id, namespace_of};
use ackee_scene::{AddedScenes, EngineRequests, Globals, Name, SceneId};

const MAIN: &str = r#"(globals: {"score": 0.0}, entities: [
    (id: Some(1), name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (id: Some(2), name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)),
     rigid_body: Some((kind: Fixed)), collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
])"#;

/// A wing of the level: a gate with a hinge under it, a crate, and a global of its own and one
/// the main scene already has. Its ids are 1, 2 and 3, as the main scene's are.
const WING: &str = r#"(globals: {"wing_open": 1.0, "score": 99.0}, entities: [
    (id: Some(1), name: Some("Gate"), transform: (translation: (20.0, 0.0, 0.0)),
     children: [(id: Some(2), name: Some("Hinge"), transform: (translation: (0.0, 1.0, 0.0)))]),
    (id: Some(3), name: Some("Crate"), transform: (translation: (20.0, 0.5, 3.0)),
     rigid_body: Some(()), collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5))))),
])"#;

fn start(name: &str) -> (Simulation, PathBuf) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/added_scenes")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::create_dir_all(dir.join("levels")).unwrap();
    std::fs::write(dir.join("level.ron"), MAIN).unwrap();
    std::fs::write(dir.join("levels/wing.ron"), WING).unwrap();
    let mut app = App::new();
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
    (app.into_simulation().expect("the scene starts"), dir)
}

/// What there is in the world: entities, their ids, physics bodies and globals.
fn census(world: &World) -> (usize, Vec<u64>, usize, Vec<(String, f64)>) {
    let mut ids: Vec<u64> = world.query_ref::<&SceneId>().map(|id| id.0).collect();
    ids.sort_unstable();
    let bodies = world
        .resource::<ackee_physics::Physics>()
        .map_or(0, ackee_physics::Physics::body_count);
    let globals = world
        .resource::<Globals>()
        .map(|g| g.0.iter().map(|(k, v)| (k.clone(), *v)).collect())
        .unwrap_or_default();
    (world.entity_count(), ids, bodies, globals)
}

fn named(world: &World, name: &str) -> Vec<ackee_ecs::Entity> {
    world
        .query_ref::<(ackee_ecs::Entity, &Name)>()
        .filter(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .collect()
}

#[test]
fn an_added_scene_comes_and_goes_entity_for_entity() {
    let (mut sim, _) = start("comes_and_goes");
    sim.step().unwrap();
    let before = census(sim.world());
    let handle = add_scene(sim.world_mut(), "levels/wing.ron").expect("a handle at once");
    assert!(
        named(sim.world(), "Gate").is_empty(),
        "nothing until the end of the frame"
    );
    sim.step().unwrap();
    // And a step more for the physics to take up the crate's body.
    sim.step().unwrap();
    let world = sim.world();
    let namespace = world.resource::<AddedScenes>().unwrap().scenes[0].namespace;
    // Both scenes have an entity 1 and 2: the main scene's keep theirs, the wing's are its own.
    assert_eq!(named(world, "Camera"), [entity_for_id(world, 1).unwrap()]);
    assert_eq!(named(world, "Floor"), [entity_for_id(world, 2).unwrap()]);
    let gate = entity_for_id(world, (namespace << NAMESPACE_SHIFT) | 1).expect("the wing's 1");
    assert_eq!(named(world, "Gate"), [gate]);
    let hinge = entity_for_id(world, (namespace << NAMESPACE_SHIFT) | 2).unwrap();
    assert_eq!(ackee_scene::hierarchy::parent(world, hinge), Some(gate));
    assert_eq!(entities_of(world, namespace).len(), 3);
    assert!(entities_of(world, 0).len() >= 2);
    // Its globals join where the world has none of the name.
    let globals = &world.resource::<Globals>().unwrap().0;
    assert_eq!(globals.get("wing_open"), Some(&1.0));
    assert_eq!(globals.get("score"), Some(&0.0), "the main scene's stays");
    assert!(
        world
            .resource::<ackee_physics::Physics>()
            .unwrap()
            .body_count()
            > before.2
    );

    assert!(remove_scene(sim.world_mut(), handle));
    assert!(!remove_scene(sim.world_mut(), handle), "once");
    sim.step().unwrap();
    sim.step().unwrap();
    // Its global stays: gameplay may have written it, and globals are the game's.
    let mut after = census(sim.world());
    after.3.retain(|(name, _)| name != "wing_open");
    assert_eq!(after, before, "the world as it was");
    assert!(named(sim.world(), "Gate").is_empty() && named(sim.world(), "Hinge").is_empty());
}

#[test]
fn a_save_with_added_scenes_loads_them_back() {
    let (mut sim, _) = start("saved");
    sim.step().unwrap();
    let handle = add_scene(sim.world_mut(), "levels/wing.ron").unwrap();
    sim.step().unwrap();
    let gate = named(sim.world(), "Gate")[0];
    let id = sim.world().get::<SceneId>(gate).unwrap().0;
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .save = Some("slot".into());
    sim.step().unwrap();
    // Taken away, then the save loaded: the wing is back with the same ids and handle.
    assert!(remove_scene(sim.world_mut(), handle));
    sim.step().unwrap();
    assert!(named(sim.world(), "Gate").is_empty());
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .load = Some("slot".into());
    sim.step().unwrap();
    let world = sim.world();
    let gate = entity_for_id(world, id).expect("the gate came back with its id");
    assert_eq!(world.get::<Name>(gate).unwrap().0, "Gate");
    assert_eq!(namespace_of(id), 1);
    let added = world
        .resource::<AddedScenes>()
        .expect("the save listed the wing");
    assert_eq!(added.scenes.len(), 1);
    assert_eq!(
        (added.scenes[0].handle, added.scenes[0].path.as_str()),
        (handle, "levels/wing.ron")
    );
    // And it can be taken away again by the handle gameplay had.
    assert!(remove_scene(sim.world_mut(), handle));
    sim.step().unwrap();
    assert!(named(sim.world(), "Gate").is_empty());
}
