//! A scene's `ragdoll` field: the demo robot gets a generated ragdoll through the game
//! plugin's spawn path and falls when it starts dynamic.
//!
//! Skips (passes with a message) when no GPU adapter is available (skinned meshes need the
//! renderer to load), unless `ACKEE_REQUIRE_GPU=1` is set.

mod support;

use std::path::Path;

use ackee_engine::animation::{Animator, update_animations_fixed};
use ackee_engine::game::spawn_scene;
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::ragdoll::{Ragdoll, RagdollMode, drive_ragdolls, read_back_ragdolls};
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;

const SCENE: &str = r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (20.0, 0.5, 20.0))))),
    (name: Some("Robot"), transform: (translation: (0.0, 0.9, 0.0)), mesh: Some(Gltf("models/robot.gltf")),
     ragdoll: Some((mode: Dynamic, strength: 0.0))),
])"#;

#[test]
fn scene_ragdoll_is_generated_for_the_robot_and_falls() {
    let renderer = match pollster::block_on(Renderer::headless(160, 120)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    world.insert_resource(Physics::default());
    let scene = SceneFile::parse(SCENE, Path::new("level.ron")).unwrap();
    let assets = support::root().join("samples/demo_assets");
    spawn_scene(&mut world, &scene, &assets).unwrap();

    let robot = world
        .query_ref::<(Entity, &Ragdoll)>()
        .map(|(entity, _)| entity)
        .next()
        .expect("the robot has a ragdoll");
    {
        let ragdoll = world.get::<Ragdoll>(robot).unwrap();
        assert_eq!(ragdoll.mode(), &RagdollMode::Dynamic);
        assert_eq!(ragdoll.strength, 0.0);
        let names: Vec<&str> = ragdoll.bone_names().collect();
        assert_eq!(
            names.len(),
            11,
            "every robot joint has a humanoid role: {names:?}"
        );
        assert!(names.contains(&"hips") && names.contains(&"forearm.R"));
        assert!(!ragdoll.is_built(), "built at the first fixed step");
    }
    let step = 1.0 / 60.0;
    for _ in 0..120 {
        update_animations_fixed(&mut world, step);
        drive_ragdolls(&mut world);
        world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
        read_back_ragdolls(&mut world, step);
    }
    let ragdoll = world.get::<Ragdoll>(robot).unwrap();
    assert!(ragdoll.is_built());
    let hips = ragdoll.bone_transform(0).unwrap().0;
    assert!(hips.y < 0.6 && hips.is_finite(), "fell over: {hips}");
    let animator = world.get::<Animator>(robot).unwrap();
    assert!(animator.fixed_step, "a ragdoll samples on fixed steps");
    assert!(animator.overrides().iter().any(Option::is_some));
    // The visible root joint follows the hips body, not the idle clip.
    let root = animator.joint_index("hips").unwrap();
    assert!(
        (animator.final_pose()[root].translation - animator.pose()[root].translation).length()
            > 0.2
    );
}
