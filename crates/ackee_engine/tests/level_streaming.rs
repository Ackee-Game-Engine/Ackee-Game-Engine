//! Phase 43c: streaming volumes, in a real headless run.
//!
//! A player walks east through one volume and back west through another. Each volume keeps a
//! sub-level with a model in it, so the levels preload real work on the I/O workers. The walk
//! runs once with the disk as it is and once with every I/O job held up, and with preloads left
//! to run in the background as a wall-clock game does: what each frame holds is the same to the
//! byte, because an add waits for its preload. No GPU.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::level_streaming::LevelStreaming;
use ackee_engine::preload::BackgroundPreloads;
use ackee_engine::prelude::*;
use ackee_engine::scene::{AssetPreloads, Name, PreloadState, SceneId};
use ackee_engine::{App, Simulation};

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/level_streaming")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("levels")).unwrap();
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::copy(
        repository.join("samples/demo_assets/models/robot.gltf"),
        dir.join("models/robot.gltf"),
    )
    .unwrap();
    std::fs::write(
        dir.join("level.ron"),
        r#"(
            sub_levels: [(path: "levels/east.ron", loaded: false), (path: "levels/west.ron", loaded: false)],
            entities: [
                (id: Some(1), name: Some("Camera"), camera: Some(())),
                (id: Some(2), name: Some("Player"), streaming_source: Some(())),
                (id: Some(3), name: Some("East gate"), transform: (translation: (50.0, 0.0, 0.0)),
                 streaming_volume: Some((half_extents: (10.0, 10.0, 10.0), levels: ["levels/east.ron"], margin: 15.0))),
                (id: Some(4), name: Some("West gate"), transform: (translation: (-50.0, 0.0, 0.0)),
                 streaming_volume: Some((half_extents: (10.0, 10.0, 10.0), levels: ["levels/west.ron"], margin: 15.0))),
            ],
        )"#,
    )
    .unwrap();
    for (side, x) in [("east", 50.0), ("west", -50.0)] {
        std::fs::write(
            dir.join(format!("levels/{side}.ron")),
            format!(
                r#"(entities: [
                    (id: Some(1), name: Some("{side} robot"), transform: (translation: ({x}, 0.0, 0.0)),
                     mesh: Some(Gltf("models/robot.gltf")),
                     animator: Some((clip: Some("Walk"), looping: true, playing: true))),
                    (id: Some(2), name: Some("{side} marker"), transform: (translation: ({x}, 3.0, 0.0))),
                ])"#
            ),
        )
        .unwrap();
    }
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
    let mut sim = app.into_simulation().expect("the scene starts");
    // Preloads run on as frames go by, as in a wall-clock game, rather than finishing at the
    // end of each fixed-step frame: only the add's wait keeps the frames from the disk.
    sim.world_mut().insert_resource(BackgroundPreloads);
    sim
}

/// Where the player is on frame `frame` of the walk: from the middle out to the east gate and
/// beyond, back past the middle to the west gate, and back to the middle.
fn walk(frame: usize) -> f32 {
    let t = frame as f32;
    match frame {
        0..80 => t,
        80..240 => 80.0 - (t - 80.0),
        _ => -80.0 + (t - 240.0),
    }
}

const FRAMES: usize = 320;

/// Every entity the world holds, exactly: its id, name and transform, in entity order.
fn frame(world: &World) -> String {
    let mut entities: Vec<(Entity, Transform)> = world
        .query_ref::<(Entity, &Transform)>()
        .map(|(entity, transform)| (entity, *transform))
        .collect();
    entities.sort_by_key(|(entity, _)| entity.to_bits());
    let mut out = String::new();
    for (entity, transform) in entities {
        let id = world.get::<SceneId>(entity).map(|id| id.0);
        let name = world.get::<Name>(entity).map(|n| n.0.clone());
        out += &format!("{entity:?} {id:?} {name:?} {transform:?}\n");
    }
    let levels: Vec<&str> = world
        .resource::<LevelStreaming>()
        .map(|s| s.added().collect())
        .unwrap_or_default();
    out += &format!("streamed {levels:?}\n");
    out
}

fn player(world: &World) -> Entity {
    world
        .query_ref::<(Entity, &Name)>()
        .find(|(_, name)| name.0 == "Player")
        .map(|(e, _)| e)
        .expect("the player")
}

/// The walk, frame by frame; and how often a level was still loading when a frame ended.
fn replay(name: &str, delay: Duration) -> (Vec<String>, usize) {
    ackee_engine::vfs::set_worker_delay(delay);
    let dir = assets(name);
    let mut sim = run(&dir);
    let mut frames = Vec::new();
    let mut loading = 0;
    for f in 0..FRAMES {
        let world = sim.world_mut();
        let player = player(world);
        world
            .insert(player, Transform::from_xyz(walk(f), 0.0, 0.0))
            .unwrap();
        sim.step().unwrap();
        frames.push(frame(sim.world()));
        let preloads = sim.world().resource::<AssetPreloads>();
        for level in ["levels/east.ron", "levels/west.ron"] {
            if preloads.and_then(|p| p.state(level)) == Some(PreloadState::Loading) {
                loading += 1;
            }
        }
    }
    ackee_engine::vfs::set_worker_delay(Duration::ZERO);
    (frames, loading)
}

#[test]
fn a_walk_through_the_volumes_replays_byte_identically_with_a_slow_disk() {
    let (fast, _) = replay("fast", Duration::ZERO);
    let (slow, loading) = replay("slow", Duration::from_millis(40));
    assert!(
        loading > 0,
        "with the slow disk the levels were still preloading when frames ended"
    );
    assert_eq!(fast.len(), slow.len());
    for (f, (a, b)) in fast.iter().zip(&slow).enumerate() {
        assert_eq!(a, b, "frame {f} differs with a slow disk");
    }

    let has = |f: usize, name: &str| fast[f].contains(&format!("Some(\"{name}\")"));
    // Not at the start.
    assert!(!has(0, "east robot") && !has(0, "west robot"));
    // The east gate's box begins at x 40: in from then, and kept within its margin.
    let east_in = (0..FRAMES).find(|&f| has(f, "east robot")).unwrap();
    assert!((40..=42).contains(&east_in), "east in on frame {east_in}");
    // The walk goes on to x 80, past the box's far side (x 60) and out of its margin there
    // too: let go after x 75, and added again once the player is back in the box.
    assert!(has(75, "east robot") && !has(76, "east robot"));
    assert!(!has(99, "east robot") && has(100, "east robot"));
    // Out once the player is more than 15 m from its box (x 25) on the way back.
    let east_out = (100..FRAMES).find(|&f| !has(f, "east robot")).unwrap();
    assert!(
        (134..=137).contains(&east_out),
        "east out on frame {east_out}"
    );
    // Then the west, the same way round.
    let west_in = (0..FRAMES).find(|&f| has(f, "west robot")).unwrap();
    assert!((200..=202).contains(&west_in), "west in on frame {west_in}");
    assert!(
        !has(FRAMES - 1, "west robot"),
        "the walk ends out of the west's margin"
    );
    // The two levels' entity 1s are different entities, in their own namespaces.
    assert!(fast[100].contains("east marker"));
    assert!(!has(100, "west robot"));
}
