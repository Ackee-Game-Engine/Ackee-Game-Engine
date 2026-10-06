//! Phase 32b: preloading, in a real headless run.
//!
//! A prefab naming an animated model is preloaded and spawned. What is checked is what the
//! roadmap promises: a preloaded prefab's spawn decodes nothing (its model can be gone from the
//! disk by then); a spawn in the middle of its own preload waits for it, and the run is the run
//! without any preload, to the byte; a fixed-step run reports the same progress every time; and
//! a scene that replaces the one that asked lets its preloads go. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::core::Time;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::preload::BackgroundPreloads;
use ackee_engine::prelude::*;
use ackee_engine::render::animation::Animator;
use ackee_engine::scene::{AssetPreloads, EngineRequests, PrefabRequest, PreloadState};
use ackee_engine::{App, Simulation};

const PREFAB: &str = "prefabs/walker.ron";

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/preload")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::copy(
        repository.join("samples/demo_assets/models/robot.gltf"),
        dir.join("models/robot.gltf"),
    )
    .unwrap();
    std::fs::write(
        dir.join(PREFAB),
        r#"(
            name: Some("Walker"),
            mesh: Some(Gltf("models/robot.gltf")),
            animator: Some((clip: Some("Walk"), looping: true, playing: true)),
            children: [(name: Some("Hat"), transform: (translation: (0.0, 2.0, 0.0)),
                        mesh: Some(Gltf("models/robot.gltf")))],
        )"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [(name: Some("Camera"), camera: Some(()))])"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("other.ron"),
        r#"(entities: [(name: Some("Elsewhere"), camera: Some(()))])"#,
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

fn preload(sim: &mut Simulation, path: &str) {
    let world = sim.world_mut();
    if world.resource::<AssetPreloads>().is_none() {
        world.insert_resource(AssetPreloads::default());
    }
    world.resource_mut::<AssetPreloads>().unwrap().request(path);
}

fn state(sim: &Simulation, path: &str) -> Option<PreloadState> {
    sim.world().resource::<AssetPreloads>()?.state(path)
}

/// Asks for a spawn at the end of the next frame, as `spawn_prefab` does.
fn spawn(sim: &mut Simulation, x: f32) -> Entity {
    let world = sim.world_mut();
    let transform = Transform::from_xyz(x, 0.0, 0.0);
    let entity = world.spawn_bundle(transform);
    if world.resource::<EngineRequests>().is_none() {
        world.insert_resource(EngineRequests::default());
    }
    world
        .resource_mut::<EngineRequests>()
        .unwrap()
        .prefabs
        .push(PrefabRequest {
            entity,
            path: PREFAB.to_owned(),
            transform,
        });
    entity
}

/// What the spawned walkers are, written out exactly: their animators' poses and every
/// entity's transform, in entity order.
fn walkers(world: &World) -> String {
    let mut out = String::new();
    let mut entities: Vec<(Entity, Transform)> = world
        .query_ref::<(Entity, &Transform)>()
        .map(|(entity, transform)| (entity, *transform))
        .collect();
    entities.sort_by_key(|(entity, _)| entity.to_bits());
    for (entity, transform) in entities {
        out += &format!("{entity:?} {transform:?}");
        if let Some(animator) = world.get::<Animator>(entity) {
            out += &format!(" {:?}", animator.pose());
        }
        out.push('\n');
    }
    out
}

/// Preloaded and ready, the prefab spawns with its model gone from the disk: the spawn found
/// it decoded in the cache and read nothing of it.
#[test]
fn a_preloaded_prefab_spawns_without_loading_anything() {
    let dir = assets("loads_nothing");
    let mut sim = run(&dir);
    sim.step().unwrap();
    preload(&mut sim, PREFAB);
    assert_eq!(state(&sim, PREFAB), Some(PreloadState::Loading));
    sim.step().unwrap();
    // A fixed-step run finishes its preloads at the end of the frame that started them.
    assert_eq!(state(&sim, PREFAB), Some(PreloadState::Ready));
    std::fs::remove_file(dir.join("models/robot.gltf")).unwrap();
    let walker = spawn(&mut sim, 0.0);
    sim.step().unwrap();
    let world = sim.world();
    assert!(
        world.get::<Animator>(walker).is_some(),
        "the walker has its animator, from a model that is no longer on the disk"
    );
    let hat = ackee_engine::scene::hierarchy::children(world, walker);
    assert_eq!(hat.len(), 1, "and its child");
}

/// A spawn asked for in the frame its preload starts waits for the preload rather than
/// decoding the model itself, and a run with preloads in it is, frame for frame, the run
/// without them. The progress a fixed-step run reports is the same on every run.
#[test]
fn a_spawn_during_its_preload_waits_and_the_run_is_the_run_without_it() {
    let replay = |name: &str, preloading: bool| {
        let dir = assets(name);
        let mut sim = run(&dir);
        let mut frames = Vec::new();
        let mut progress = Vec::new();
        for frame in 0..40 {
            if preloading && frame == 3 {
                preload(&mut sim, PREFAB);
            }
            if frame == 3 || frame == 20 {
                spawn(&mut sim, frame as f32);
            }
            sim.step().unwrap();
            frames.push(walkers(sim.world()));
            progress.push(state(&sim, PREFAB));
        }
        (frames, progress)
    };
    let (plain, none) = replay("without", false);
    assert!(none.iter().all(Option::is_none));
    let (preloaded, progress) = replay("with", true);
    assert_eq!(preloaded.len(), plain.len());
    for (frame, (a, b)) in preloaded.iter().zip(&plain).enumerate() {
        assert_eq!(a, b, "frame {frame} differs with the preload");
    }
    assert!(
        plain[3].contains("JointPose"),
        "the walker spawned in frame 3"
    );
    let (_, again) = replay("again", true);
    assert_eq!(progress, again, "the progress is the same every run");
    assert_eq!(progress[3], Some(PreloadState::Ready));
}

/// In a wall-clock game the decoding happens on the I/O workers while frames go by, and the
/// state says so until it is done.
#[test]
fn in_the_background_a_preload_is_loading_until_it_is_ready() {
    let dir = assets("background");
    let mut sim = run(&dir);
    sim.world_mut().insert_resource(BackgroundPreloads);
    sim.step().unwrap();
    preload(&mut sim, PREFAB);
    let mut frames = 0;
    loop {
        sim.step().unwrap();
        frames += 1;
        match state(&sim, PREFAB) {
            Some(PreloadState::Ready) => break,
            Some(PreloadState::Loading) => {}
            other => panic!("the preload went {other:?}"),
        }
        assert!(frames < 10_000, "the preload never finished");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let walker = spawn(&mut sim, 0.0);
    sim.step().unwrap();
    assert!(sim.world().get::<Animator>(walker).is_some());
}

/// A file that is not there, or is not an asset, fails, and says so in the log; what a spawn
/// of it does is what it did before preloads.
#[test]
fn a_preload_of_nothing_fails() {
    let dir = assets("fails");
    let mut sim = run(&dir);
    preload(&mut sim, "prefabs/nobody.ron");
    std::fs::write(dir.join("notes.txt"), "not an asset").unwrap();
    preload(&mut sim, "notes.txt");
    sim.step().unwrap();
    assert_eq!(
        state(&sim, "prefabs/nobody.ron"),
        Some(PreloadState::Failed)
    );
    assert_eq!(state(&sim, "notes.txt"), Some(PreloadState::Failed));
    // A model on its own, and a path written another way, is one asset.
    preload(&mut sim, "./models\\robot.gltf");
    sim.step().unwrap();
    assert_eq!(state(&sim, "models/robot.gltf"), Some(PreloadState::Ready));
}

/// Preloads belong to the scene that asked for them. Once another scene has replaced it (and
/// spawned), they are let go.
#[test]
fn a_replaced_scene_lets_its_preloads_go() {
    let dir = assets("scene_change");
    let mut sim = run(&dir);
    preload(&mut sim, PREFAB);
    sim.step().unwrap();
    assert_eq!(state(&sim, PREFAB), Some(PreloadState::Ready));
    sim.world_mut()
        .resource_mut::<EngineRequests>()
        .unwrap()
        .load_scene = Some("other.ron".to_owned());
    sim.step().unwrap();
    assert_eq!(state(&sim, PREFAB), None);
    // The new scene's own preloads are its own.
    preload(&mut sim, PREFAB);
    sim.step().unwrap();
    assert_eq!(state(&sim, PREFAB), Some(PreloadState::Ready));
    assert!(sim.world().resource::<Time>().is_some());
}
