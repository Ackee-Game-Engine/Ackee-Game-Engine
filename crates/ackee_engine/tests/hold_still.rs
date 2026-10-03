//! Phase 32a: the game's clock paused and scaled, in a real headless run.
//!
//! A scene with something of everything that moves by the game's time -- a falling crate, an
//! animated robot, a fountain of sparks, a storm and its wind -- stepped at a fixed 1/60 s.
//! Paused, none of it moves and no fixed tick runs while the real clock goes on; at half speed
//! a second of frames is half a second of fixed ticks, which simulate exactly what half a
//! second unscaled does. No GPU: everything here is simulation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ackee_engine::core::{FixedTime, Time};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::netplay::{set_time_paused, set_time_scale};
use ackee_engine::prelude::*;
use ackee_engine::render::ParticleEmitter;
use ackee_engine::render::animation::Animator;
use ackee_engine::weather::Weather;
use ackee_engine::{App, Simulation};

const SCENE: &str = r#"(
    environment: (
        seed: 3,
        weather: Some((
            time_of_day: 11.0,
            day_length: 240.0,
            advance_time: true,
            preset: Some("storm"),
        )),
    ),
    entities: [
        (name: Some("Camera"), camera: Some(())),
        (name: Some("Ground"), rigid_body: Some((kind: Fixed)),
         collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
        (
            name: Some("Crate"),
            transform: (translation: (0.0, 6.0, 0.0), rotation: (10.0, 20.0, 30.0)),
            rigid_body: Some((kind: Dynamic)),
            collider: Some((shape: Cuboid(half_extents: (0.5, 0.5, 0.5)))),
        ),
        (
            name: Some("Robot"),
            mesh: Some(Gltf("robot.gltf")),
            animator: Some((clip: Some("Walk"), looping: true, playing: true)),
        ),
        (
            name: Some("Sparks"),
            transform: (translation: (2.0, 1.0, 0.0)),
            particles: Some((rate: 40.0, max_particles: 200, lifetime: (1.0, 2.0),
                speed: (1.0, 3.0), direction: (0.0, 1.0, 0.0), spread_degrees: 30.0,
                gravity: (0.0, -9.8, 0.0), wind: 1.0)),
        ),
    ],
)"#;

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/hold_still")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("content/weather")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    for preset in ["clear", "storm"] {
        let file = format!("{preset}.weather.ron");
        std::fs::copy(
            repository.join("content/weather").join(&file),
            dir.join("content/weather").join(&file),
        )
        .unwrap();
    }
    std::fs::copy(
        repository.join("samples/demo_assets/models/robot.gltf"),
        dir.join("robot.gltf"),
    )
    .unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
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

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

/// Everything in the world that moves by the game's time, written out exactly.
fn state(world: &World) -> String {
    let crate_ = world.get::<Transform>(named(world, "Crate")).unwrap();
    let robot = world.get::<Animator>(named(world, "Robot")).unwrap();
    let sparks = world
        .get::<ParticleEmitter>(named(world, "Sparks"))
        .unwrap();
    let particles: Vec<_> = sparks
        .particles
        .iter()
        .map(|p| (p.position, p.velocity, p.age))
        .collect();
    format!(
        "tick {} | crate {:?} {:?} | robot {:?} | sparks {} {:?} | weather {:x} | elapsed {:?}",
        world.resource::<FixedTime>().unwrap().tick(),
        crate_.translation,
        crate_.rotation,
        robot.pose(),
        sparks.elapsed,
        particles,
        world.resource::<Weather>().unwrap().hash(),
        world.resource::<Time>().unwrap().elapsed(),
    )
}

/// Paused, a fixed-step run simulates nothing: not a tick, not a particle, not a joint, not a
/// raindrop of the storm. The real clock runs on, for the menu. Unpaused, the world goes on
/// from exactly where it stopped. And the whole run -- pause and all -- repeats to the byte.
#[test]
fn paused_the_world_holds_still_and_the_run_repeats() {
    let replay = |name: &str| {
        let dir = assets(name);
        let mut sim = run(&dir);
        for _ in 0..30 {
            sim.step().unwrap();
        }
        assert!(set_time_paused(sim.world_mut(), true));
        sim.step().unwrap();
        let paused_at = state(sim.world());
        let real = sim.world().resource::<Time>().unwrap().real_elapsed();
        for frame in 0..90 {
            sim.step().unwrap();
            assert_eq!(state(sim.world()), paused_at, "paused frame {frame} moved");
            assert_eq!(
                sim.world().resource::<Time>().unwrap().delta(),
                Duration::ZERO
            );
        }
        let time = sim.world().resource::<Time>().unwrap();
        assert_eq!(
            time.real_elapsed() - real,
            Duration::from_secs_f64(1.0 / 60.0) * 90
        );
        assert!(set_time_paused(sim.world_mut(), false));
        sim.step().unwrap();
        let resumed = state(sim.world());
        assert_ne!(resumed, paused_at, "unpaused, the world goes on");
        for _ in 0..30 {
            sim.step().unwrap();
        }
        (paused_at, state(sim.world()))
    };
    let first = replay("pause_a");
    let second = replay("pause_b");
    assert_eq!(first, second, "a run with a pause in it repeats");
}

/// The pause costs the world nothing it would otherwise have simulated: thirty frames, a
/// pause of any length, then thirty more is the fixed-step state of sixty frames unpaused.
#[test]
fn a_pause_leaves_the_simulation_where_an_unpaused_run_would_be() {
    let dir = assets("pause_vs_none");
    let mut paused = run(&dir);
    let mut plain = run(&dir);
    for _ in 0..30 {
        paused.step().unwrap();
        plain.step().unwrap();
    }
    set_time_paused(paused.world_mut(), true);
    for _ in 0..45 {
        paused.step().unwrap();
    }
    set_time_paused(paused.world_mut(), false);
    for _ in 0..30 {
        paused.step().unwrap();
        plain.step().unwrap();
    }
    assert_eq!(state(paused.world()), state(plain.world()));
}

/// At scale 0.5 a second of frames runs thirty fixed ticks, each the usual sixtieth, so the
/// crate, the sparks' clock and the storm are exactly where half a second unscaled leaves them.
/// The fixed step's own rate, which is netplay's, is never touched.
#[test]
fn at_half_speed_a_second_is_half_a_second_of_fixed_ticks() {
    let dir = assets("half_speed");
    let mut slow = run(&dir);
    let mut plain = run(&dir);
    assert!(set_time_scale(slow.world_mut(), 0.5));
    for _ in 0..60 {
        slow.step().unwrap();
    }
    for _ in 0..30 {
        plain.step().unwrap();
    }
    let ticks = |sim: &Simulation| sim.world().resource::<FixedTime>().unwrap().tick();
    assert_eq!(ticks(&slow), ticks(&plain));
    let fixed = |sim: &Simulation| {
        let world = sim.world();
        let crate_ = world.get::<Transform>(named(world, "Crate")).unwrap();
        (
            crate_.translation,
            crate_.rotation,
            world.resource::<Weather>().unwrap().hash(),
        )
    };
    assert_eq!(fixed(&slow), fixed(&plain));
    let time = slow.world().resource::<Time>().unwrap();
    assert_eq!(
        time.elapsed(),
        plain.world().resource::<Time>().unwrap().elapsed()
    );
    assert_eq!(
        time.real_elapsed(),
        Duration::from_secs_f64(1.0 / 60.0) * 60
    );
    let fixed_time = slow.world().resource::<FixedTime>().unwrap();
    assert_eq!(fixed_time.rate(), 1.0);
    // And a scale the clock does not take is refused, leaving it as it was.
    assert!(!set_time_scale(slow.world_mut(), -1.0));
    assert!(!set_time_scale(slow.world_mut(), f32::NAN));
    assert_eq!(slow.world().resource::<Time>().unwrap().scale(), 0.5);
}
