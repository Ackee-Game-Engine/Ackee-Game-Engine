//! Splines at run time (Phase 78b, ABI 1.51): a scene's `spline` section is kept as the curve
//! beside what the editor baked from it, asked of in the world, and changes nothing else.

use std::path::PathBuf;

use ackee_engine::game::{GameAssets, GamePlugin, GameReport};
use ackee_engine::prelude::{Children, Transform, Vec3};
use ackee_engine::splines::{self, SplinePath};
use ackee_engine::{App, Simulation};

/// A road at (4, 0, 0) turned a quarter about Y with an instance child, as the editor saves a
/// baked spline (`with_section` false: the same scene with no `spline` section).
fn scene(with_section: bool) -> String {
    let section = if with_section {
        r#"spline: Some((points: [(position: (0.0, 0.0, 0.0)), (position: (8.0, 0.0, 0.0)), (position: (8.0, 0.0, -8.0), roll: 15.0)])),"#
    } else {
        ""
    };
    format!(
        r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 2.0, 8.0)), camera: Some(())),
    (name: Some("Road"), transform: (translation: (4.0, 0.0, 0.0), rotation: (0.0, 90.0, 0.0)), {section}
     children: [(name: Some("Spline Instance 1"), transform: (translation: (2.0, 0.0, 0.0)))]),
])"#
    )
}

fn run(name: &str, with_section: bool) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/splines")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::write(dir.join("level.ron"), scene(with_section)).unwrap();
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

fn find(sim: &Simulation, name: &str) -> ackee_engine::prelude::Entity {
    sim.world()
        .query_ref::<(ackee_engine::prelude::Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("{name}"))
}

/// The curve is kept beside the baked children and asked of in the world: it starts where the
/// road's transform puts its first point, runs along the turned X axis, is as long as the curve
/// (the transform does not scale), and the world curve follows the road when it moves. A run of
/// the scene reports the same with the section and without it.
#[test]
fn a_scene_s_spline_is_kept_and_asked_of_in_the_world() {
    let mut sim = run("kept", true);
    sim.step().unwrap();
    let road = find(&sim, "Road");
    let world = sim.world();
    let path = world.get::<SplinePath>(road).expect("the curve is kept");
    let local = path.curve.length() as f32;
    let children = world
        .get::<Children>(road)
        .expect("the baked instance stays");
    assert_eq!(children.0.len(), 1);
    assert!((splines::length(world, road).unwrap() - local).abs() < 1e-4);
    let start = splines::sample(world, road, 0.0).unwrap();
    assert!((start.position - Vec3::new(4.0, 0.0, 0.0)).length() < 1e-5);
    // Local +X turned a quarter about Y is world -Z.
    assert!((start.forward - Vec3::NEG_Z).length() < 1e-4, "{start:?}");
    let end = splines::sample(world, road, 1.0e6).unwrap();
    assert!(
        (end.position - Vec3::new(-4.0, 0.0, -8.0)).length() < 1e-4,
        "{end:?}"
    );
    let along = splines::nearest(world, road, Vec3::new(4.5, 3.0, -4.0)).unwrap();
    assert!((along - 4.0).abs() < 0.5, "{along}");
    assert!(splines::sample(world, find(&sim, "Camera"), 0.0).is_none());
    assert!(splines::sample(world, road, f32::NAN).is_none());

    // Moved, the world curve moves with it (remade after the transforms).
    sim.world_mut()
        .get_mut::<Transform>(road)
        .unwrap()
        .translation
        .y = 3.0;
    let stale = splines::sample(sim.world(), road, 0.0).unwrap();
    assert!((stale.position.y - 3.0).abs() > 1.0, "not propagated yet");
    sim.step().unwrap();
    let moved = splines::sample(sim.world(), road, 0.0).unwrap();
    assert!((moved.position - Vec3::new(4.0, 3.0, 0.0)).length() < 1e-5);

    // The section changes nothing a report prints.
    let mut plain = run("plain", false);
    let mut with = run("with", true);
    for _ in 0..10 {
        plain.step().unwrap();
        with.step().unwrap();
    }
    assert_eq!(
        GameReport::capture(with.world()).to_json(),
        GameReport::capture(plain.world()).to_json()
    );
}

/// The bridge the host reaches the curve through answers as the engine does.
#[test]
fn the_script_bridge_answers_from_the_curve() {
    use ackee_engine::script_host::SplineApi;
    let mut sim = run("bridge", true);
    sim.step().unwrap();
    let road = find(&sim, "Road");
    let bridge = splines::EngineSplines;
    let world = sim.world();
    let frame = bridge.sample(world, road, 3.0).unwrap();
    let engine = splines::sample(world, road, 3.0).unwrap();
    assert_eq!(frame.position, engine.position.to_array());
    assert_eq!(frame.up, engine.up.to_array());
    assert_eq!(bridge.length(world, road), splines::length(world, road));
    assert_eq!(
        bridge.nearest(world, road, [5.0, 0.0, -1.0]),
        splines::nearest(world, road, Vec3::new(5.0, 0.0, -1.0))
    );
    assert_eq!(bridge.length(world, find(&sim, "Camera")), None);
}
