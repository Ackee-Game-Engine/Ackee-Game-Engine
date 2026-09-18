//! Depth of field and motion blur on the GPU.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_core::{FixedTime, Time};
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DepthOfField, DirectionalLight, Exposure, MaterialDesc, MeshRenderer,
    MotionBlur, PhysicalCamera, PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// A 256-wide frame, so a smear of a hundred pixels has room to be a hundred pixels.
const WIDTH: u32 = 256;
const HEIGHT: u32 = 128;
/// Meters a pixel covers across the frame, at one meter from a 90-degree vertical camera:
/// two meters tall, twice that wide, over WIDTH pixels.
const METRES_PER_PIXEL: f32 = 4.0 / WIDTH as f32;

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
                anti_aliasing: AntiAliasing::None,
                ..Default::default()
            });
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A bright bar on a black background, at `x` meters, seen down -Z from the origin.
///
/// The camera has a 90-degree *vertical* field of view, so at `z = -1` the frame is two
/// meters tall and, at an aspect of two, four meters wide: a pixel across is
/// [`METRES_PER_PIXEL`] meters.
fn bar_world(renderer: &mut Renderer, x: f32) -> (World, Entity) {
    let bar = renderer.upload_mesh(&MeshData::cube(0.05));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.0; 4],
        // Bright enough that it is still above the threshold once a blur has spread it.
        emissive: [20.0; 3],
        ..Default::default()
    });
    let mut world = World::new();
    world.insert_resource(Time::default());
    world.insert_resource(FixedTime::default());
    world.spawn_bundle((
        Transform::default(),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            near: 0.05,
            far: 100.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    let entity = world.spawn_bundle((
        Transform::from_xyz(x, 0.0, -1.0),
        MeshRenderer {
            mesh: bar,
            material,
        },
    ));
    (world, entity)
}

/// An 85 mm at f/1.4 on a full-frame sensor, focused at `focus` meters. A bar at one meter
/// is about twenty pixels across through it, and a stop of defocus is about as wide again.
fn portrait_lens(focus: f32) -> PhysicalCamera {
    PhysicalCamera {
        aperture: 1.4,
        focal_length: 85.0,
        sensor_height: 24.0,
        focus_distance: focus,
        ..Default::default()
    }
}

fn step(world: &mut World) {
    if let Some(time) = world.resource_mut::<Time>() {
        time.update_with_delta(std::time::Duration::from_secs_f64(1.0 / 60.0));
    }
}

/// The pixels along the middle row that are lit at all.
fn lit_span(image: &ImageData) -> (u32, u32, u32) {
    let y = HEIGHT / 2;
    let lit: Vec<u32> = (0..WIDTH).filter(|&x| image.pixel(x, y)[0] > 4).collect();
    let first = lit.first().copied().unwrap_or(0);
    let last = lit.last().copied().unwrap_or(0);
    (first, last, lit.len() as u32)
}

#[test]
fn a_full_shutter_smears_a_moving_bar_by_how_far_it_moved() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let pixels_moved = 40.0;
    let metres_moved = pixels_moved * METRES_PER_PIXEL;
    let (mut world, bar) = bar_world(&mut renderer, 0.0);

    // A still frame first: the pre-pass needs a previous transform to compare against.
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        motion_blur: Some(MotionBlur {
            shutter: 1.0,
            samples: 32,
            max_pixels: 128.0,
        }),
        ..Default::default()
    });
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let still = renderer.read_pixels().unwrap();
    let (_, _, still_width) = lit_span(&still);
    assert!(
        still_width > 0 && still_width < 24,
        "a still bar is a bar: {still_width} pixels"
    );

    // Now move it, and the smear should be about as long as the move.
    if let Some(transform) = world.get_mut::<Transform>(bar) {
        transform.translation.x += metres_moved;
    }
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let smeared = renderer.read_pixels().unwrap();
    let (_, _, smear_width) = lit_span(&smeared);
    let grew = smear_width as f32 - still_width as f32;
    assert!(
        (grew - pixels_moved).abs() < pixels_moved * 0.35,
        "a bar that moved {pixels_moved} pixels grew by {grew} \
         ({still_width} -> {smear_width})"
    );
}

#[test]
fn half_a_shutter_is_half_the_smear() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let pixels_moved = 40.0;
    let metres_moved = pixels_moved * METRES_PER_PIXEL;
    let mut widths = Vec::new();
    for shutter in [1.0f32, 0.5] {
        let (mut world, bar) = bar_world(&mut renderer, 0.0);
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            tonemapping: false,
            exposure: Exposure::Manual(1.0),
            motion_blur: Some(MotionBlur {
                shutter,
                samples: 32,
                max_pixels: 128.0,
            }),
            ..Default::default()
        });
        // Twice: a fresh world can hand out the same entity ids as the last one, and the
        // motion history is keyed by id -- so the first frame of a new world compares against
        // the old world's transforms. The second frame is the still one.
        for _ in 0..2 {
            step(&mut world);
            renderer.render_world(&world).unwrap();
        }
        let still = lit_span(&renderer.read_pixels().unwrap()).2;
        if let Some(transform) = world.get_mut::<Transform>(bar) {
            transform.translation.x += metres_moved;
        }
        step(&mut world);
        renderer.render_world(&world).unwrap();
        widths.push(lit_span(&renderer.read_pixels().unwrap()).2 as f32 - still as f32);
    }
    let ratio = widths[0] / widths[1].max(1.0);
    assert!(
        (ratio - 2.0).abs() < 0.6,
        "a full shutter smears {} and a half one {}, a ratio of {ratio}",
        widths[0],
        widths[1]
    );
}

#[test]
fn a_bar_out_of_focus_spreads_and_one_in_focus_does_not() {
    for tier in [Tier::Full, Tier::Downlevel] {
        let _guard = gpu_lock();
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let (mut world, _) = bar_world(&mut renderer, 0.0);
        // A fast, long lens. It frames much tighter than the 90 degrees the camera had, which
        // is the point: a wide lens has so much depth of field that nothing is ever out of it.
        let lens = portrait_lens;

        // The bar through the same lens but with no depth of field, for what "sharp" is: the
        // lens decides the field of view, and so how many pixels the bar covers.
        for camera in world.query::<&mut Camera>() {
            camera.physical = Some(lens(1.0));
        }
        step(&mut world);
        renderer.render_world(&world).unwrap();
        let sharp = lit_span(&renderer.read_pixels().unwrap()).2;
        assert!(
            (16..40).contains(&sharp),
            "{tier:?}: the bar is about twenty-four pixels, got {sharp}"
        );

        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            tonemapping: false,
            exposure: Exposure::Manual(1.0),
            depth_of_field: Some(DepthOfField {
                max_radius: 24.0,
                samples: 32,
            }),
            ..Default::default()
        });

        // Focused on the bar, then focused at thirty centimeters -- which puts the bar at a
        // meter well behind the focus plane, where the lens formula says its circle is far
        // past the twenty-four pixels the settings cap it at.
        let mut widths = Vec::new();
        for focus in [1.0f32, 0.3] {
            for camera in world.query::<&mut Camera>() {
                camera.physical = Some(lens(focus));
            }
            step(&mut world);
            renderer.render_world(&world).unwrap();
            widths.push(lit_span(&renderer.read_pixels().unwrap()).2);
        }
        assert!(
            widths[0].abs_diff(sharp) <= 4,
            "{tier:?}: focused on the bar it stays as sharp as it was: {sharp} -> {}",
            widths[0]
        );
        let spread = widths[1] as f32 - widths[0] as f32;
        assert!(
            spread > 20.0,
            "{tier:?}: out of focus the bar went {} -> {} (spread {spread})",
            widths[0],
            widths[1]
        );
    }
}

/// The near field bleeds on the Full tier and not on the Downlevel one: a separable blur can
/// only soften a pixel that is itself out of focus, so a blurred foreground cannot reach onto
/// a sharp background there. That is the one thing the two tiers do differently, and it is
/// worth a test of its own rather than a sentence in a comment.
#[test]
fn the_near_field_bleeds_on_the_full_tier() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let (mut world, _) = bar_world(&mut renderer, 0.0);
    for camera in world.query::<&mut Camera>() {
        camera.physical = Some(portrait_lens(1.0));
    }
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let sharp = lit_span(&renderer.read_pixels().unwrap()).2;

    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        depth_of_field: Some(DepthOfField {
            max_radius: 24.0,
            samples: 32,
        }),
        ..Default::default()
    });
    // Focused at twelve meters: the bar at one is in the near field, and the background it
    // covers is at the far plane and effectively in focus.
    for camera in world.query::<&mut Camera>() {
        camera.physical = Some(portrait_lens(12.0));
    }
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let bled = lit_span(&renderer.read_pixels().unwrap()).2;
    assert!(
        bled as f32 - sharp as f32 > 20.0,
        "a near-field bar spreads onto the sharp background: {sharp} -> {bled}"
    );
}

#[test]
fn the_debug_views_show_the_circle_and_the_velocity() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let pixels_moved = 40.0;
    let metres_moved = pixels_moved * METRES_PER_PIXEL;
    let (mut world, bar) = bar_world(&mut renderer, 0.0);
    for camera in world.query::<&mut Camera>() {
        camera.physical = Some(portrait_lens(12.0));
    }

    renderer.set_debug_view(ackee_render::DebugView::CircleOfConfusion);
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let coc = renderer.read_pixels().unwrap();
    // The bar is a meter away and the lens is focused at twelve, so it is in the near field:
    // the cool tint, not the warm one.
    let pixel = coc.pixel(WIDTH / 2, HEIGHT / 2);
    assert!(
        pixel[2] > pixel[0],
        "a near-field pixel is cool, got {pixel:?}"
    );

    renderer.set_debug_view(ackee_render::DebugView::Velocity);
    for camera in world.query::<&mut Camera>() {
        camera.physical = None;
    }
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let still = renderer.read_pixels().unwrap();
    if let Some(transform) = world.get_mut::<Transform>(bar) {
        transform.translation.x += metres_moved;
    }
    step(&mut world);
    renderer.render_world(&world).unwrap();
    let moving = renderer.read_pixels().unwrap();
    let brightness = |image: &ImageData| {
        (0..WIDTH)
            .map(|x| u32::from(image.pixel(x, HEIGHT / 2)[0]))
            .sum::<u32>()
    };
    assert!(
        brightness(&moving) > brightness(&still),
        "the velocity view lights up where something moved: {} vs {}",
        brightness(&still),
        brightness(&moving)
    );
}
