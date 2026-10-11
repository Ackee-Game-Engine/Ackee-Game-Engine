//! Particles that collide with the physics scene and fire sub-emitters (Phase 41c), in a
//! headless run.

use std::path::PathBuf;

use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::{App, Simulation};
use ackee_render::ParticleEmitter;

/// A ground collider at y = 0 and an emitter 2 m above it whose particles fall, bounce off
/// the ground and throw sparks (a sub-emitter from its own file) where they hit.
const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Ground"), transform: (translation: (0.0, -0.5, 0.0)),
     rigid_body: Some((kind: Fixed)),
     collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Rain"), transform: (translation: (0.0, 2.0, 0.0)),
     particles: Some((
        rate: 0.0, burst: 30, max_particles: 30, lifetime: (4.0, 4.0), speed: (0.0, 0.5),
        area: (1.0, 0.0, 1.0), gravity: (0.0, -9.8, 0.0),
        collision: Some((response: Bounce, bounce: 0.3, friction: 0.1)),
        sub_emitters: [(on: Collision, particles: "spark.particles.ron", count: 2)],
     ))),
])"#;

const SPARK: &str = r#"(rate: 0.0, burst: 0, max_particles: 500, lifetime: (0.3, 0.3),
    speed: (1.0, 2.0), emitting: false)"#;

fn start(name: &str) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/particle_collision")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
    std::fs::write(dir.join("spark.particles.ron"), SPARK).unwrap();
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
    app.into_simulation().expect("the scene starts")
}

fn emitter(sim: &Simulation) -> &ParticleEmitter {
    sim.world()
        .query_ref::<&ParticleEmitter>()
        .next()
        .expect("the rain emitter")
}

#[test]
fn falling_particles_bounce_off_the_ground_and_throw_sparks() {
    let mut sim = start("bounce");
    assert_eq!(emitter(&sim).children.len(), 1, "the spark file was read");
    let mut sparks = 0;
    let mut lowest = f32::INFINITY;
    for _ in 0..120 {
        sim.step().unwrap();
        let rain = emitter(&sim);
        for p in &rain.particles {
            lowest = lowest.min(rain.position_of(p).y);
        }
        sparks = sparks.max(rain.children[0].1.particles.len());
    }
    assert!(lowest > -0.01, "nothing fell through the ground: {lowest}");
    assert!(sparks >= 30, "two sparks a hit, thirty particles: {sparks}");
    assert_eq!(
        emitter(&sim).particles.len(),
        30,
        "bouncing keeps them alive"
    );
}

#[test]
fn the_same_rain_lands_the_same_way_every_run() {
    let run = |name| {
        let mut sim = start(name);
        for _ in 0..90 {
            sim.step().unwrap();
        }
        let rain = emitter(&sim);
        rain.particles
            .iter()
            .map(|p| rain.position_of(p).to_array())
            .collect::<Vec<_>>()
    };
    assert_eq!(run("first"), run("second"));
}

/// The report carries every named emitter's particles (Phase 41): how many are alive, its
/// sparks with it, and a hash of them, the same every run, so the parity runs cover effects.
#[test]
fn the_report_counts_and_hashes_the_particles() {
    let run = |name| {
        let mut sim = start(name);
        for _ in 0..90 {
            sim.step().unwrap();
        }
        let alive = emitter(&sim)
            .with_children()
            .map(|e| e.particles.len() as u32)
            .sum::<u32>();
        (ackee_engine::game::GameReport::capture(sim.world()), alive)
    };
    let (first, alive) = run("report_first");
    let (count, _) = first.particles["Rain"];
    assert_eq!(count, alive);
    assert!(count > 30, "the rain and its sparks: {count}");
    assert!(first.to_json().contains(
        "\"particles\": {
    \"Rain\": ["
    ));
    let (second, _) = run("report_second");
    assert_eq!(first.particles, second.particles);
}

/// ABI 1.49's `particle_count` and `particle_state_hash` answer through the engine's bridge
/// what the report says of the emitter, sparks and all; an entity without one answers nothing.
#[test]
fn gameplay_reads_an_emitters_particles_as_the_report_does() {
    use ackee_script_host::RenderExtrasApi;
    let mut sim = start("abi_1_49");
    for _ in 0..90 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let rain = world
        .query_ref::<(ackee_engine::prelude::Entity, &ParticleEmitter)>()
        .next()
        .map(|(entity, _)| entity)
        .unwrap();
    let bridge = ackee_engine::render_extras_api::EngineRenderExtras;
    let report = ackee_engine::game::GameReport::capture(world);
    assert_eq!(
        bridge.particles(world, rain),
        Some(report.particles["Rain"])
    );
    let camera = world
        .query_ref::<(ackee_engine::prelude::Entity, &ackee_render::Camera)>()
        .next()
        .map(|(entity, _)| entity)
        .unwrap();
    assert_eq!(bridge.particles(world, camera), None);
    // Where `save_delete` finds the slots (ABI 1.49).
    assert!(world.resource::<ackee_engine::scene::SaveDir>().is_some());
}
