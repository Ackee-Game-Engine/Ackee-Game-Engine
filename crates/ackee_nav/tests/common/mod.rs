//! Fixture scenes for the navigation tests.

#![allow(dead_code)]

use ackee_nav::{AgentType, BakeSettings, NavInput};
use glam::Vec3;

/// A ground slab from (-min) to (max) with its top at y = 0.
pub fn ground(input: &mut NavInput, min_x: f32, min_z: f32, max_x: f32, max_z: f32) {
    input.add_box(Vec3::new(min_x, -0.5, min_z), Vec3::new(max_x, 0.0, max_z));
}

/// Settings covering the box, with `tile` cells a tile.
pub fn settings(min: Vec3, max: Vec3, tile: u32) -> BakeSettings {
    BakeSettings {
        bounds_min: min,
        bounds_max: max,
        tile_size: tile,
        ..BakeSettings::default()
    }
}

/// A two-storey building on a 24 x 16 m lot: the upper floor (top at 3 m) covers x -10..0,
/// z -6..6, over the open ground floor; a 2 m-wide stair along z -6..-4 climbs from the ground
/// at x = 4.8 to the upper floor at x = 0, twelve 0.25 m steps.
pub fn two_storey() -> NavInput {
    let mut input = NavInput::default();
    ground(&mut input, -12.0, -8.0, 12.0, 8.0);
    input.add_box(Vec3::new(-10.0, 2.7, -6.0), Vec3::new(0.0, 3.0, 6.0));
    for i in 0..12 {
        let x0 = 0.4 * i as f32;
        let top = 3.0 - 0.25 * i as f32;
        input.add_box(Vec3::new(x0, 0.0, -6.0), Vec3::new(x0 + 0.4, top, -4.0));
    }
    input
}

/// Bounds for [`two_storey`].
pub fn two_storey_settings(tile: u32) -> BakeSettings {
    settings(
        Vec3::new(-12.0, -1.0, -8.0),
        Vec3::new(12.0, 8.0, 8.0),
        tile,
    )
}

/// The agents most tests use: a human, a big one and a flyer.
pub fn agents() -> Vec<AgentType> {
    let human = AgentType::human("human");
    let big = AgentType {
        name: "big".into(),
        radius: 0.9,
        height: 2.6,
        step_height: 0.5,
        ..AgentType::human("big")
    };
    let flyer = AgentType {
        name: "flyer".into(),
        radius: 0.3,
        fly: true,
        ..AgentType::human("flyer")
    };
    vec![human, big, flyer]
}

/// The length of a polyline.
pub fn length(points: &[Vec3]) -> f32 {
    points.windows(2).map(|w| (w[1] - w[0]).length()).sum()
}
