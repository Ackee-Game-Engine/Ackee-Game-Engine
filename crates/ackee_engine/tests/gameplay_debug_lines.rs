//! Debug lines from gameplay (Phase 31d) reach the renderer's debug lines, beside the physics
//! ones, and a packaged game whose settings switch them off draws none.
//!
//! What a module's `debug_line` puts in the queue, in either language, is the script host's
//! tests (`front_of_house_from_gameplay_code`, which compares the Rust and C++ probes to the
//! bit); this is the rest of the way.
//!
//! The renderer test skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_engine::game::{draw_gameplay_debug, take_gameplay_debug_lines};
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::{DebugLineRequest, DebugLineSettings, DebugLines};

fn queue(world: &mut World, count: usize) {
    let lines = (0..count)
        .map(|i| DebugLineRequest {
            from: [i as f32, 0.0, -2.0],
            to: [i as f32, 1.0, -2.0],
            color: [1.0, 0.5, 0.0, 1.0],
            on_top: i % 2 == 0,
        })
        .collect();
    world.insert_resource(DebugLines { lines });
}

#[test]
fn a_frame_s_lines_are_taken_once_and_dropped_when_switched_off() {
    let mut world = World::new();
    queue(&mut world, 3);
    let lines = take_gameplay_debug_lines(&mut world);
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[1].from, Vec3::new(1.0, 0.0, -2.0));
    assert!(lines[0].on_top && !lines[1].on_top);
    assert!(
        take_gameplay_debug_lines(&mut world).is_empty(),
        "a line lasts one frame"
    );

    // A packaged game with `[debug] lines = false`: drawn nowhere, and still drained.
    world.insert_resource(DebugLineSettings { enabled: false });
    queue(&mut world, 4);
    assert!(take_gameplay_debug_lines(&mut world).is_empty());
    assert!(world.resource::<DebugLines>().unwrap().lines.is_empty());
}

#[test]
fn a_module_s_lines_reach_the_renderer() {
    let renderer = match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    world.spawn_bundle((Transform::from_xyz(0.0, 0.5, 2.0), Camera::default()));

    queue(&mut world, 5);
    assert_eq!(draw_gameplay_debug(&mut world), 5);
    world.resource_scope::<Renderer, _>(|world, renderer| renderer.render_world(world).unwrap());
    assert_eq!(world.resource::<Renderer>().unwrap().stats().debug_lines, 5);

    // Switched off, the next frame draws none.
    world.insert_resource(DebugLineSettings { enabled: false });
    queue(&mut world, 5);
    assert_eq!(draw_gameplay_debug(&mut world), 0);
    world.resource_scope::<Renderer, _>(|world, renderer| renderer.render_world(world).unwrap());
    assert_eq!(world.resource::<Renderer>().unwrap().stats().debug_lines, 0);
}
