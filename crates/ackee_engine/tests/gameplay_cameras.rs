//! Phase 87c: gameplay cameras in a real headless run.
//!
//! A character walks by recorded input past a wall with a spring-arm camera behind it; the arm
//! shortens against the wall and grows back once past. A second rig, an orbit, is blended to,
//! and a shake and a field-of-view kick are laid over it. The run is made twice from the same
//! recording, and the camera's transform and field of view are compared bit for bit on every
//! frame. No GPU.

use std::path::{Path, PathBuf};

use ackee_engine::game::{GameAssets, GamePlugin, InputReplay};
use ackee_engine::gameplay_cameras::cameras::{BlendCurve, ModifierDesc, ShakeDesc};
use ackee_engine::gameplay_cameras::{self, CameraRig};
use ackee_engine::physics::Physics;
use ackee_engine::platform::{InputRecording, KeyCode, KeyEvent};
use ackee_engine::prelude::*;
use ackee_engine::scene::Name;
use ackee_engine::schedule::Stage;
use ackee_engine::{App, Simulation};

const LEVEL: &str = r#"(
    entities: [
        (id: Some(1), name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
         collider: Some((shape: Cuboid(half_extents: (30.0, 0.5, 30.0))))),
        // A wall the camera's arm would pass through while the walker is beside it.
        (id: Some(2), name: Some("Wall"), transform: (translation: (0.0, 2.0, 3.0)),
         collider: Some((shape: Cuboid(half_extents: (2.0, 2.0, 0.25))))),
        (id: Some(3), name: Some("Walker"), transform: (translation: (-8.0, 0.95, 0.0)),
         collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4))),
         character_controller: Some((step_height: 0.35, max_slope_degrees: 50.0, snap_to_ground: 0.3)),
         components: [], pawn: Some((player: 0))),
        (id: Some(4), name: Some("Camera"), camera: Some(()),
         camera_rig: Some((rig: Some((mode: SpringArm(length: 5.0, pivot: 1.5, lag: 0.3), fov: 70.0))))),
        (id: Some(5), name: Some("Orbit"),
         camera_rig: Some((rig: Some((mode: Orbit(distance: 6.0, height: 3.0, speed: 30.0), fov: 50.0)), target: Some(3)))),
    ],
)"#;

const INPUT: &str = r#"(axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)]) })"#;

fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/gameplay_cameras")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), LEVEL).unwrap();
    std::fs::write(dir.join("input.ron"), INPUT).unwrap();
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
        input_map: Some(dir.join("input.ron")),
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let recording = InputRecording {
        events: vec![
            KeyEvent {
                frame: 20,
                key: KeyCode::KeyD,
                down: true,
            },
            KeyEvent {
                frame: 200,
                key: KeyCode::KeyD,
                down: false,
            },
        ],
        ..InputRecording::default()
    };
    app.world_mut().insert_resource(InputReplay(recording));
    // The walker walks by the replayed axis, as gameplay would move it.
    app.add_system_to(Stage::FixedUpdate, |world: &mut World| {
        let right = match (
            world.resource::<ackee_engine::platform::InputMap>(),
            world.resource::<ackee_engine::platform::Input>(),
        ) {
            (Some(map), Some(input)) => map.axis(input, "MoveRight"),
            _ => 0.0,
        };
        let walker = world
            .query_ref::<(Entity, &Name)>()
            .find(|(_, n)| n.0 == "Walker")
            .map(|(e, _)| e);
        if let Some(walker) = walker
            && world.resource::<Physics>().is_some()
        {
            world.resource_scope::<Physics, _>(|world, physics| {
                physics.move_character(
                    world,
                    walker,
                    Vec3::new(right * 0.1, -0.05, 0.0),
                    1.0 / 60.0,
                );
            });
        }
    });
    app.into_simulation().unwrap()
}

/// One run: the camera's bits every frame, and the spring arm's shortest length.
fn run(name: &str) -> (Vec<u64>, f32) {
    let dir = assets(name);
    let mut sim = game(&dir);
    let mut bits = Vec::new();
    let mut shortest = f32::MAX;
    for frame in 0..320 {
        if frame == 230 {
            let world = sim.world_mut();
            let camera = find(world, "Camera");
            let orbit = find(world, "Orbit");
            assert!(gameplay_cameras::set_view_target(
                world,
                camera,
                camera,
                0.0,
                BlendCurve::Linear
            ));
            assert!(gameplay_cameras::set_view_target(
                world,
                camera,
                orbit,
                0.5,
                BlendCurve::EaseInOut
            ));
            gameplay_cameras::shake(
                world,
                ShakeDesc {
                    duration: 0.4,
                    frequency: 14.0,
                    position: [0.05, 0.05, 0.0],
                    rotation: [1.0, 1.0, 0.5],
                    blend_out: 0.2,
                    seed: 11,
                },
                1.0,
            );
            gameplay_cameras::add_modifier(
                world,
                ModifierDesc {
                    fov: 8.0,
                    duration: 0.6,
                    blend_in: 0.1,
                    blend_out: 0.2,
                    ..ModifierDesc::default()
                },
            )
            .unwrap();
        }
        sim.step().unwrap();
        let world = sim.world();
        let camera = find(world, "Camera");
        bits.push(gameplay_cameras::view_bits(world, camera).unwrap());
        if let Some(arm) = world.get::<CameraRig>(camera).and_then(|r| r.rig.arm) {
            shortest = shortest.min(arm);
        }
    }
    (bits, shortest)
}

#[test]
fn camera_motion_replays_byte_identically() {
    let (first, shortest) = run("a");
    assert!(shortest < 4.0, "the arm met the wall: {shortest}");
    let moving = first.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(moving > 100, "the camera moved on {moving} frames");
    let (second, again) = run("b");
    assert_eq!(shortest.to_bits(), again.to_bits());
    assert_eq!(first, second, "bit for bit, every frame");
}
