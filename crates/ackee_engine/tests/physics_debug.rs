//! Physics debug drawing reaches the renderer while `PhysicsDebugDraw` is enabled.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::Path;
use std::time::Duration;

use ackee_engine::game::{PhysicsDebugDraw, draw_physics_debug, spawn_scene};
use ackee_engine::physics::Physics;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;

const SCENE: &str = r#"(entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 3.0, 8.0), look_at: Some((0.0, 0.0, 0.0))), camera: Some(())),
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (5.0, 0.5, 5.0))))),
    (name: Some("Ball"), transform: (translation: (0.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some((shape: Ball(radius: 0.5)))),
])"#;

#[test]
fn physics_debug_lines_are_drawn_while_enabled() {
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
    let scene = SceneFile::parse(SCENE, Path::new("level.ron")).unwrap();
    spawn_scene(&mut world, &scene, Path::new(".")).unwrap();
    let mut physics = Physics::default();
    physics.step(&mut world, Duration::from_micros(16_667));
    world.insert_resource(physics);

    let render = |world: &mut World| {
        world.resource_scope::<Renderer, _>(|world, renderer| {
            renderer.render_world(world).unwrap();
            renderer.stats().debug_lines
        })
    };
    // Off by default (and without the resource at all).
    assert_eq!(draw_physics_debug(&mut world), 0);
    world.insert_resource(PhysicsDebugDraw::default());
    assert_eq!(draw_physics_debug(&mut world), 0);
    assert_eq!(render(&mut world), 0);

    world.resource_mut::<PhysicsDebugDraw>().unwrap().enabled = true;
    let queued = draw_physics_debug(&mut world);
    assert!(
        queued > 12,
        "the floor's box and the ball's outline: {queued}"
    );
    assert_eq!(render(&mut world) as usize, queued);
    // The queue lasts one frame.
    assert_eq!(render(&mut world), 0);
}
