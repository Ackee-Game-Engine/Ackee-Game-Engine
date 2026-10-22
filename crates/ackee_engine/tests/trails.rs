//! Trails (Phase 41e) in a headless run: an entity's trail follows where it is in the world,
//! under a moving parent, and a particle's trail follows the particle.

use std::path::PathBuf;

use ackee_core::math::Vec3;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::{App, Simulation};
use ackee_render::{ParticleEmitter, TrailRenderer};
use ackee_scene::Transform;

/// A car with a tail light a metre behind it, which leaves a trail, and a fountain whose
/// particles leave trails of their own.
const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Car"),
     children: [
        (name: Some("Tail light"), transform: (translation: (0.0, 0.0, -1.0)),
         trail: Some((lifetime: 0.5, min_distance: 0.1, width: (0.2, 0.0))))
     ]),
    (name: Some("Fountain"), transform: (translation: (5.0, 0.0, 0.0)),
     particles: Some((
        rate: 0.0, burst: 8, max_particles: 8, lifetime: (0.8, 0.8), speed: (3.0, 3.0),
        gravity: (0.0, -2.0, 0.0),
        trail: Some((lifetime: 0.3, min_distance: 0.05)),
     ))),
])"#;

fn start() -> Simulation {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-scratch/trails");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), SCENE).unwrap();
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

#[test]
fn trails_follow_entities_through_their_parents_and_particles() {
    let mut sim = start();
    let car = sim
        .world()
        .query_ref::<(ackee_ecs::Entity, &ackee_scene::Name)>()
        .find(|(_, n)| n.0 == "Car")
        .map(|(e, _)| e)
        .expect("the car");
    // The car drives along x at three metres a second.
    for frame in 1..=30 {
        sim.world_mut()
            .get_mut::<Transform>(car)
            .unwrap()
            .translation = Vec3::new(frame as f32 * 0.05, 0.0, 0.0);
        sim.step().unwrap();
    }
    let light = sim
        .world()
        .query_ref::<&TrailRenderer>()
        .next()
        .expect("the tail light's trail");
    let points: Vec<Vec3> = light.trail.points().map(|p| p.position).collect();
    assert!(points.len() >= 3, "{points:?}");
    // Where the light is in the world: a metre behind the car, wherever the car is.
    assert!(
        (points[0] - Vec3::new(1.5, 0.0, -1.0)).length() < 1e-4,
        "{:?}",
        points[0]
    );
    assert!(
        points
            .iter()
            .all(|p| (p.z + 1.0).abs() < 1e-4 && p.y.abs() < 1e-4)
    );
    assert!(
        points.windows(2).all(|w| w[0].x > w[1].x),
        "newest first, back along the road: {points:?}"
    );
    // Half a second of points at most.
    assert!(light.trail.points().all(|p| p.age <= 0.5));
    // Every fountain particle has a trail, its head where the particle is.
    let fountain = sim.world().query_ref::<&ParticleEmitter>().next().unwrap();
    assert_eq!(fountain.trails.len(), fountain.particles.len());
    for (trail, particle) in fountain.trails.iter().zip(&fountain.particles) {
        let head = trail.points().next().expect("a point").position;
        assert!((head - fountain.position_of(particle)).length() < 1e-4);
    }
}
