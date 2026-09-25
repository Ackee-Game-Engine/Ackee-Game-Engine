//! Soft shadows, contact shadows and the coloured shadow layer.
//!
//! All three are the Full tier's, and all three are off until a scene asks: these tests turn
//! them on and check that the frame changed the way the physics says it should. Skips (passes
//! with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.
//!
//! The scenes all use a low sun -- two metres sideways for every metre down -- and put what
//! casts the shadow off to one side, outside the camera's view. That way the frame holds the
//! shadow and nothing else: a caster in shot would put its own silhouette in every row these
//! tests measure, and a silhouette is sharper than any penumbra.

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::shadows::ShadowSettings;
use ackee_render::{
    Camera, DirectionalLight, GpuMesh, Material, MaterialDesc, MaterialTemplate, MeshRenderer,
    PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const WIDTH: u32 = 256;
const HEIGHT: u32 = 128;
/// Metres the shadow runs sideways for every metre the light falls.
const SUN_RUN: f32 = 2.0;
/// How high the camera sits above the floor it watches.
const CAMERA_HEIGHT: f32 = 6.0;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != Tier::Full {
                eprintln!("skipping: soft and contact shadows need the Full tier");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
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
    renderer.read_pixels().unwrap()
}

fn luma(image: &ImageData, x: u32, y: u32) -> f32 {
    let p = image.pixel(x, y);
    (f32::from(p[0]) * 0.2126 + f32::from(p[1]) * 0.7152 + f32::from(p[2]) * 0.0722) / 255.0
}

/// How many pixels of the row `y` are neither lit nor fully in shadow: the penumbra, measured.
///
/// A hard edge crosses from one to the other in a pixel or two, whatever antialiasing leaves;
/// a soft one takes as many pixels as the penumbra is wide.
fn penumbra_pixels(image: &ImageData, y: u32) -> usize {
    let row: Vec<f32> = (0..WIDTH).map(|x| luma(image, x, y)).collect();
    let low = row.iter().copied().fold(f32::MAX, f32::min);
    let high = row.iter().copied().fold(f32::MIN, f32::max);
    // A row with no shadow in it has no penumbra either, whatever the noise says.
    if high - low < 0.05 {
        return 0;
    }
    row.iter()
        .filter(|&&v| v > low + (high - low) * 0.25 && v < low + (high - low) * 0.75)
        .count()
}

struct Floor {
    plane: Handle<GpuMesh>,
    cube: Handle<GpuMesh>,
    grey: Handle<Material>,
}

fn floor_assets(renderer: &mut Renderer) -> Floor {
    Floor {
        plane: renderer.upload_mesh(&MeshData::plane(400.0, 1.0)),
        cube: renderer.upload_mesh(&MeshData::cube(1.0)),
        grey: renderer.create_material(MaterialDesc {
            base_color: [0.8, 0.8, 0.8, 1.0],
            roughness: 1.0,
            metallic: 0.0,
            ..Default::default()
        }),
    }
}

/// A lit floor under a low sun `sun_degrees` wide, seen from straight above the origin.
fn floor_scene(floor: &Floor, sun_degrees: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, CAMERA_HEIGHT, 0.01).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            far: 400.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-SUN_RUN, -1.0, 0.0), Vec3::Z),
        DirectionalLight {
            intensity: 0.5,
            ambient: [0.02; 3],
            shadows: true,
            angular_diameter: sun_degrees,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor.plane,
            material: floor.grey,
        },
    ));
    world
}

/// A bar `height` metres up, placed so that its shadow lands across the origin. The light runs
/// `SUN_RUN` metres sideways for every metre it falls, so the bar sits that much to one side --
/// well outside a camera six metres up.
fn spawn_caster(world: &mut World, floor: &Floor, height: f32, material: Handle<Material>) {
    world.spawn_bundle((
        Transform::from_xyz(SUN_RUN * height, height, 0.0).with_scale(Vec3::new(0.5, 0.5, 60.0)),
        MeshRenderer {
            mesh: floor.cube,
            material,
        },
    ));
}

#[test]
fn a_shadow_softens_with_the_width_of_the_sun_and_stays_sharp_under_a_point_one() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = floor_assets(&mut renderer);
    let edge = |renderer: &mut Renderer, sun: f32, soft: bool| {
        renderer.set_shadow_settings(ShadowSettings {
            soft,
            ..Default::default()
        });
        let mut world = floor_scene(&floor, sun);
        spawn_caster(&mut world, &floor, 8.0, floor.grey);
        let image = render(renderer, &world);
        penumbra_pixels(&image, HEIGHT / 2)
    };

    let point_sun = edge(&mut renderer, 0.0, true);
    let wide_sun = edge(&mut renderer, 2.0, true);
    assert!(
        wide_sun > point_sun + 2,
        "a sun two degrees wide throws a penumbra and a sun of no width does not: \
         {point_sun} -> {wide_sun}"
    );
    // And with the filter off, the same two-degree sun is as sharp as the point one: the sun's
    // width is only ever read by the soft filter.
    let hard = edge(&mut renderer, 2.0, false);
    assert!(
        hard <= point_sun + 2,
        "the sun's width does nothing with soft shadows off: {hard} against {point_sun}"
    );
}

#[test]
fn a_shadow_widens_with_the_distance_to_what_casts_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = floor_assets(&mut renderer);
    renderer.set_shadow_settings(ShadowSettings {
        soft: true,
        ..Default::default()
    });
    let edge = |renderer: &mut Renderer, height: f32| {
        let mut world = floor_scene(&floor, 1.0);
        spawn_caster(&mut world, &floor, height, floor.grey);
        penumbra_pixels(&render(renderer, &world), HEIGHT / 2)
    };
    let near = edge(&mut renderer, 1.5);
    let far = edge(&mut renderer, 12.0);
    assert!(
        far > near,
        "a bar twelve metres up throws a wider penumbra than one at a metre and a half: \
         {near} -> {far}"
    );
}

#[test]
fn contact_shadows_darken_the_gap_a_cascade_cannot_resolve() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = floor_assets(&mut renderer);
    // A slab a few centimetres off the floor, kept out of the cascades so that whatever
    // shadow it throws is the march's alone: the line along its edge, where a cascade's bias
    // is as wide as the gap and loses the contact.
    let slab = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        cast_shadows: false,
        ..Default::default()
    });
    let frame = |renderer: &mut Renderer, contact: bool| {
        renderer.set_shadow_settings(ShadowSettings {
            contact,
            ..Default::default()
        });
        let mut world = floor_scene(&floor, 0.5);
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.06, 0.0).with_scale(Vec3::new(2.0, 0.04, 2.0)),
            MeshRenderer {
                mesh: floor.cube,
                material: slab,
            },
        ));
        render(renderer, &world)
    };

    let plain = frame(&mut renderer, false);
    let marched = frame(&mut renderer, true);
    let mut darkened = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (before, after) = (luma(&plain, x, y), luma(&marched, x, y));
            assert!(
                after <= before + 1e-3,
                "the contact march only ever takes light away: ({x}, {y}) {before} -> {after}"
            );
            if after < before - 0.1 {
                darkened += 1;
            }
        }
    }
    // The line along the slab's edge: its two metres are about forty pixels of the frame.
    assert!(
        darkened >= 20,
        "the march finds the gap along the slab: {darkened} pixels darkened"
    );
    // And nothing else. The open floor and the slab's top face the sun with nothing between,
    // and a march that set off into the floor under it would darken all of them.
    assert!(
        darkened < (WIDTH * HEIGHT / 50) as usize,
        "the march darkens the line and not the open floor: {darkened} pixels"
    );
}

#[test]
fn red_glass_tints_the_shadow_it_casts() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = floor_assets(&mut renderer);
    renderer.set_shadow_settings(ShadowSettings::default());
    let red_glass = renderer.create_material(MaterialDesc {
        base_color: [1.0, 0.05, 0.05, 0.6],
        roughness: 0.1,
        template: MaterialTemplate::Transparent,
        ..Default::default()
    });
    let mut world = floor_scene(&floor, 0.5);
    spawn_caster(&mut world, &floor, 6.0, red_glass);
    let glass = render(&mut renderer, &world);

    // The same pane, opaque and grey: what an ordinary caster leaves is a grey shadow.
    let mut world = floor_scene(&floor, 0.5);
    spawn_caster(&mut world, &floor, 6.0, floor.grey);
    let opaque = render(&mut renderer, &world);

    let redness = |image: &ImageData| {
        let p = image.pixel(WIDTH / 2, HEIGHT / 2);
        (f32::from(p[0]) + 1.0) / (f32::from(p[2]) + 1.0)
    };
    assert!(
        redness(&glass) > redness(&opaque) * 1.2,
        "the shadow of red glass is redder than the shadow of a grey slab: {} against {}",
        redness(&glass),
        redness(&opaque)
    );
    let lit = glass.pixel(WIDTH / 2, HEIGHT / 2);
    assert!(
        lit[0] > lit[2],
        "and it is red rather than merely dark: {lit:?}"
    );
}

#[test]
fn turning_the_filters_off_leaves_the_frame_exactly_as_it_was() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = floor_assets(&mut renderer);
    let mut frames = Vec::new();
    for settings in [
        ShadowSettings::default(),
        ShadowSettings {
            soft: true,
            contact: true,
            ..Default::default()
        },
        ShadowSettings::default(),
    ] {
        renderer.set_shadow_settings(settings);
        let mut world = floor_scene(&floor, 0.5);
        spawn_caster(&mut world, &floor, 4.0, floor.grey);
        frames.push(render(&mut renderer, &world).rgba8);
    }
    assert_ne!(
        frames[0], frames[1],
        "turning the filters on changes the frame"
    );
    assert_eq!(
        frames[0], frames[2],
        "and turning them off again gives back the frame byte for byte"
    );
}
