//! Debug lines: drawn over the frame for one frame, hidden behind geometry unless on top, on
//! both tiers.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::PathBuf;

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DebugLine, MaterialDesc, MaterialTemplate, MeshRenderer, PostSettings, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

/// A grey unlit cube 2 m wide at the origin, seen from 5 m away on +Z, on black.
fn cube_scene(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 5.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    let cube = renderer.upload_mesh(&MeshData::cube(2.0));
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.3, 0.3, 0.3, 1.0],
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: cube,
            material,
        },
    ));
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        ..Default::default()
    });
    world
}

/// Whether any pixel within three rows of `row`, in columns `xs`, has mostly the given channel.
fn line_in(image: &ImageData, row: u32, xs: std::ops::Range<u32>, channel: usize) -> bool {
    (row - 3..row + 3).any(|y| {
        xs.clone().any(|x| {
            let p = image.pixel(x, y);
            p[channel] > 150 && (0..3).filter(|&c| c != channel).all(|c| p[c] < 100)
        })
    })
}

#[test]
fn debug_lines_draw_for_one_frame_behind_or_over_geometry() {
    let Some(mut renderer) = headless_renderer(160, 120) else {
        return;
    };
    let tiers: &[Tier] = if renderer.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    for &tier in tiers {
        renderer.set_tier(tier).unwrap();
        let world = cube_scene(&mut renderer);
        renderer.render_world(&world).unwrap();
        let plain = renderer.read_pixels().unwrap();
        assert_eq!(renderer.stats().debug_lines, 0);

        // A red line across the view through the cube, on top; a green one behind the cube.
        renderer.draw_debug_lines([
            DebugLine {
                from: Vec3::new(-10.0, 0.0, 0.0),
                to: Vec3::new(10.0, 0.0, 0.0),
                color: [1.0, 0.0, 0.0, 1.0],
                on_top: true,
            },
            DebugLine {
                from: Vec3::new(-10.0, -0.5, -3.0),
                to: Vec3::new(10.0, -0.5, -3.0),
                color: [0.0, 1.0, 0.0, 1.0],
                on_top: false,
            },
        ]);
        renderer.render_world(&world).unwrap();
        let lined = renderer.read_pixels().unwrap();
        save(&lined, &format!("debug_lines_{tier:?}.png"));
        assert_eq!(renderer.stats().debug_lines, 2);

        // Over the cube (the middle of the image, columns 54 to 106) the red line shows. The
        // green one, 8 m away and half a meter lower (around row 66), is hidden there but shows
        // beside the cube.
        assert!(
            line_in(&lined, 60, 70..90, 0),
            "{tier:?}: red over the cube"
        );
        assert!(
            !line_in(&lined, 66, 70..90, 1),
            "{tier:?}: green hidden by the cube"
        );
        assert!(
            line_in(&lined, 66, 2..20, 1),
            "{tier:?}: green beside the cube"
        );

        // The queue empties once drawn.
        renderer.render_world(&world).unwrap();
        assert_eq!(
            renderer.read_pixels().unwrap().rgba8,
            plain.rgba8,
            "{tier:?}"
        );
        assert_eq!(renderer.stats().debug_lines, 0);
    }
}
