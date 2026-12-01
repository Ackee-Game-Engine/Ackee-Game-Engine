//! Planar reflections (ADR 0153): a mirror shows the scene itself.
//!
//! A polished metal floor under a black sky, a red ball and a green one standing on it, and a
//! blue ball under it. Without a mirror the floor has nothing to reflect and is black; with a
//! [`PlanarReflection`] on it the balls stand on their own images. No curve, no bloom and a
//! fixed exposure of 1, so a pixel is the light that reached it.
//!
//! The Full tier draws them; the Downlevel tier draws the frame it drew. Skips (passes with a
//! message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, DirectionalLight, Exposure, MaterialDesc, MaterialTemplate, MeshRenderer,
    PlanarReflection, PostSettings, RenderError, Renderer, Room, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const WIDTH: u32 = 200;
const HEIGHT: u32 = 150;

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(name))
            .unwrap();
    }
}

/// A flat colour that is the same from every side, so a ball and its image are one colour.
fn flat(renderer: &mut Renderer, colour: [f32; 3]) -> ackee_core::Handle<ackee_render::Material> {
    renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [colour[0], colour[1], colour[2], 1.0],
        ..Default::default()
    })
}

/// The stage: a camera looking down across a polished metal floor, a red ball in the middle
/// of it and a green one two metres to its left, each standing on the floor, and a blue ball
/// under it. Returns the floor.
fn stage(renderer: &mut Renderer, world: &mut World) -> Entity {
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.5, 8.0).looking_at(Vec3::new(0.0, 0.4, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    let ball = renderer.upload_mesh(&MeshData::sphere(0.7, 32, 24));
    for (colour, at) in [
        ([1.0, 0.0, 0.0], Vec3::new(0.0, 0.7, 0.0)),
        ([0.0, 1.0, 0.0], Vec3::new(-2.0, 0.7, 0.0)),
        // Under the floor: behind the mirror, and in nobody's view.
        ([0.0, 0.0, 1.0], Vec3::new(1.5, -1.2, 0.0)),
    ] {
        let material = flat(renderer, colour);
        world.spawn_bundle((
            Transform::from_translation(at),
            MeshRenderer {
                mesh: ball,
                material,
            },
        ));
    }
    let floor = renderer.upload_mesh(&MeshData::plane(24.0, 1.0));
    let polished = renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        metallic: 1.0,
        roughness: 0.05,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: polished,
        },
    ))
}

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 120 && p[1] < 70 && p[2] < 70
}

fn is_green(p: [u8; 4]) -> bool {
    p[1] > 120 && p[0] < 70 && p[2] < 70
}

fn is_blue(p: [u8; 4]) -> bool {
    p[2] > 120 && p[0] < 70 && p[1] < 70
}

/// The pixels `test` keeps: how many, and their middle.
fn blob(image: &ImageData, test: impl Fn([u8; 4]) -> bool) -> (usize, f32, f32) {
    let (mut count, mut x_sum, mut y_sum) = (0usize, 0.0f32, 0.0f32);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if test(image.pixel(x, y)) {
                count += 1;
                x_sum += x as f32;
                y_sum += y as f32;
            }
        }
    }
    let n = count.max(1) as f32;
    (count, x_sum / n, y_sum / n)
}

/// The same, of the pixels below the row `from`.
fn blob_below(image: &ImageData, from: f32, test: impl Fn([u8; 4]) -> bool) -> (usize, f32, f32) {
    let (mut count, mut x_sum, mut y_sum) = (0usize, 0.0f32, 0.0f32);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if y as f32 > from && test(image.pixel(x, y)) {
                count += 1;
                x_sum += x as f32;
                y_sum += y as f32;
            }
        }
    }
    let n = count.max(1) as f32;
    (count, x_sum / n, y_sum / n)
}

/// A mirror floor shows the balls standing on it: each on its own side, upside down under
/// itself, and not the one behind the mirror. Taken away, the frame is the one it was.
#[test]
fn a_mirror_shows_what_stands_in_front_of_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = World::new();
    let floor = stage(&mut renderer, &mut world);
    let plain = render(&mut renderer, &world);
    save(&plain, "planar_plain.png");
    let (red_ball, red_x, red_y) = blob(&plain, is_red);
    let (green_ball, green_x, green_y) = blob(&plain, is_green);
    assert!(
        red_ball > 150 && green_ball > 150,
        "both balls are in the frame"
    );
    assert_eq!(
        blob(&plain, is_blue).0,
        0,
        "the floor hides the one under it"
    );
    // Where each ball's lowest pixel is: its image is all below that.
    let lowest = |image: &ImageData, test: fn([u8; 4]) -> bool| {
        (0..HEIGHT)
            .rev()
            .find(|&y| (0..WIDTH).any(|x| test(image.pixel(x, y))))
            .unwrap() as f32
    };
    let (red_foot, green_foot) = (lowest(&plain, is_red), lowest(&plain, is_green));

    let _ = world.insert(
        floor,
        PlanarReflection {
            half_size: [12.0, 12.0],
            resolution: 1.0,
            ..Default::default()
        },
    );
    let mirrored = render(&mut renderer, &world);
    save(&mirrored, "planar_mirrored.png");
    // Each ball's image: under it, as big as it is give or take what the angle does, in its
    // own column of the frame (a floor mirror turns a picture upside down, not round).
    let (red_image, red_image_x, red_image_y) = blob_below(&mirrored, red_foot, is_red);
    let (green_image, green_image_x, green_image_y) = blob_below(&mirrored, green_foot, is_green);
    assert!(
        red_image * 2 > red_ball && red_image < red_ball * 2,
        "the red ball's image is about its size: {red_image} of {red_ball} pixels"
    );
    assert!(
        green_image * 2 > green_ball && green_image < green_ball * 2,
        "the green ball's image is about its size: {green_image} of {green_ball} pixels"
    );
    assert!(
        red_image_y > red_y && green_image_y > green_y,
        "each image is under its ball"
    );
    assert!(
        (red_image_x - red_x).abs() < 4.0 && (green_image_x - green_x).abs() < 6.0,
        "each image is in its ball's column: red {red_image_x} under {red_x}, green \
         {green_image_x} under {green_x}"
    );
    assert!(green_image_x < red_image_x, "left stays left");
    // The balls themselves are drawn as they were.
    let (red_now, ..) = blob(&mirrored, is_red);
    assert!(red_now >= red_ball + red_image.min(red_ball / 2));
    assert_eq!(
        blob(&mirrored, is_blue).0,
        0,
        "what is behind the mirror is not in it"
    );

    // Switched off by its strength, and then taken away: the frame it was.
    let _ = world.insert(
        floor,
        PlanarReflection {
            strength: 0.0,
            ..Default::default()
        },
    );
    let off = render(&mut renderer, &world);
    assert_eq!(
        blob_below(&off, red_foot, is_red).0,
        0,
        "no strength, no image"
    );
    world.remove::<PlanarReflection>(floor);
    let after = render(&mut renderer, &world);
    assert!(
        after.rgba8 == plain.rgba8,
        "without a mirror the frame is what it was"
    );
}

/// A mirror the camera is behind, or that is out of view, costs nothing and shows nothing;
/// and a rough floor does not take the reflection.
#[test]
fn a_mirror_is_drawn_only_where_it_can_be_seen_in() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = World::new();
    let floor = stage(&mut renderer, &mut world);
    let plain = render(&mut renderer, &world);
    let foot = (0..HEIGHT)
        .rev()
        .find(|&y| (0..WIDTH).any(|x| is_red(plain.pixel(x, y))))
        .unwrap() as f32;
    // A mirror face down: the camera is behind it.
    let face_down = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0).with_scale(Vec3::new(1.0, -1.0, 1.0)),
        PlanarReflection {
            half_size: [12.0, 12.0],
            ..Default::default()
        },
    ));
    let behind = render(&mut renderer, &world);
    assert!(
        behind.rgba8 == plain.rgba8,
        "a mirror seen from behind is none"
    );
    world.despawn(face_down);
    // A mirror somewhere the camera is not looking.
    let elsewhere = world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 500.0),
        PlanarReflection::default(),
    ));
    let away = render(&mut renderer, &world);
    assert!(away.rgba8 == plain.rgba8, "a mirror out of view is none");
    world.despawn(elsewhere);
    // The floor as a mirror that only takes a surface smoother than it is.
    let _ = world.insert(
        floor,
        PlanarReflection {
            half_size: [12.0, 12.0],
            max_roughness: 0.02,
            ..Default::default()
        },
    );
    let rough = render(&mut renderer, &world);
    assert_eq!(
        blob_below(&rough, foot, is_red).0,
        0,
        "a floor rougher than the mirror takes shows no image"
    );
}

/// A mirror shows what the camera's rooms cull. A yellow ball stands in a room with no door,
/// which the camera, outside every room, cannot see into: the ball is left out of the frame,
/// and is in the mirror all the same. Nothing else here keeps a culled room's meshes (no
/// shadows, no probes, no rays), so it is the mirror that asks for them.
#[test]
fn a_mirror_shows_what_the_cameras_rooms_cull() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = World::new();
    let floor = stage(&mut renderer, &mut world);
    let ball = renderer.upload_mesh(&MeshData::sphere(0.7, 32, 24));
    let material = flat(&mut renderer, [1.0, 1.0, 0.0]);
    // To the right of the red ball and clear of the floor, so the room holds the ball alone.
    let at = Vec3::new(2.0, 1.0, 0.0);
    world.spawn_bundle((
        Transform::from_translation(at),
        MeshRenderer {
            mesh: ball,
            material,
        },
    ));
    world.spawn_bundle((
        Transform::from_translation(at),
        Room {
            half_extents: Vec3::splat(0.85),
            offset: Vec3::ZERO,
        },
    ));
    let is_yellow = |p: [u8; 4]| p[0] > 170 && p[1] > 170 && p[2] < 90;

    renderer.set_room_culling(false);
    let (whole, ..) = blob(&render(&mut renderer, &world), is_yellow);
    assert!(whole > 150, "without culling the ball is in the frame");
    renderer.set_room_culling(true);
    let culled = render(&mut renderer, &world);
    assert_eq!(
        blob(&culled, is_yellow).0,
        0,
        "its room hides it from the camera"
    );

    let _ = world.insert(
        floor,
        PlanarReflection {
            half_size: [12.0, 12.0],
            resolution: 1.0,
            ..Default::default()
        },
    );
    let mirrored = render(&mut renderer, &world);
    save(&mirrored, "planar_culled_room.png");
    let (image, ..) = blob(&mirrored, is_yellow);
    assert!(
        image * 2 > whole && image < whole * 2,
        "the ball's image is about its size, though the ball is culled: {image} of {whole} pixels"
    );
}

/// The Downlevel tier has no planar reflections: a mirror changes nothing there.
#[test]
fn downlevel_draws_the_frame_it_drew() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    let mut world = World::new();
    let floor = stage(&mut renderer, &mut world);
    let plain = render(&mut renderer, &world);
    let _ = world.insert(
        floor,
        PlanarReflection {
            half_size: [12.0, 12.0],
            ..Default::default()
        },
    );
    let mirrored = render(&mut renderer, &world);
    assert!(mirrored.rgba8 == plain.rgba8);
}

/// The deferred pipeline's lighting pass takes the reflection as the forward pass does.
#[test]
fn the_deferred_pipeline_shows_the_mirror_too() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_render_pipeline(Some(ackee_render::deferred::RenderPipeline::Deferred));
    let mut world = World::new();
    let floor = stage(&mut renderer, &mut world);
    let plain = render(&mut renderer, &world);
    let (red_ball, ..) = blob(&plain, is_red);
    let foot = (0..HEIGHT)
        .rev()
        .find(|&y| (0..WIDTH).any(|x| is_red(plain.pixel(x, y))))
        .unwrap() as f32;
    let _ = world.insert(
        floor,
        PlanarReflection {
            half_size: [12.0, 12.0],
            resolution: 1.0,
            ..Default::default()
        },
    );
    let mirrored = render(&mut renderer, &world);
    save(&mirrored, "planar_deferred.png");
    let (red_image, ..) = blob_below(&mirrored, foot, is_red);
    assert!(
        red_image * 2 > red_ball && red_image < red_ball * 2,
        "the red ball's image is about its size: {red_image} of {red_ball} pixels"
    );
    assert_eq!(blob(&mirrored, is_blue).0, 0);
}
