//! The moon as the key light: a scene with no `sun` whose `moon` casts shadows.
//!
//! The renderer's main light is the `sun` where there is one, else the first light with
//! shadows, so a sunless night lit by a shadowed moon hands the moon the cascades. What these
//! check is the rest of it: the moon's shadows fall on both tiers, and the sky is still told
//! that the light is the moon -- a night sky with the moon's own scattering and the stars,
//! byte for byte the sky of the same night with a sun far under the horizon -- rather than a
//! day sky drawn from the moon's direction. Skips (passes with a message) when no GPU adapter
//! is available, unless `ACKEE_REQUIRE_GPU=1` is set; `WGPU_BACKEND=dx12` runs it on D3D12.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::atmosphere::AtmosphereSettings;
use ackee_render::{
    Camera, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PostSettings, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 64;

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier && renderer.set_tier(tier).is_err() {
                eprintln!("skipping {tier:?}: this adapter cannot run it");
                return None;
            }
            // Linear radiance in the pixels: no tonemapping, no bloom, a fixed exposure.
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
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

/// The direction towards a body this many degrees up, in the south (-Z).
fn up_at(elevation_degrees: f32) -> Vec3 {
    let radians = elevation_degrees.to_radians();
    Vec3::new(0.0, radians.sin(), -radians.cos())
}

fn moon_light(to_moon: Vec3, shadows: bool) -> (Transform, DirectionalLight) {
    (
        Transform::default().looking_to(-to_moon, Vec3::Y),
        DirectionalLight {
            color: [0.75, 0.8, 1.0],
            intensity: 3.0,
            ambient: [0.02, 0.02, 0.03],
            shadows,
            moon: true,
            ..Default::default()
        },
    )
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn luminance(image: &ImageData, x: u32, y: u32) -> f64 {
    let p = image.pixel(x, y);
    f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2])
}

/// The night sky with no sun in the scene is the night sky with one far under the horizon.
///
/// Both nights have the same moon, eight degrees up in the middle of the frame. One also has
/// a `sun` fifteen degrees under the horizon, so the moon is an extra light there and the
/// renderer's old path draws it; the other has no sun, and the moon -- with shadows -- is the
/// key light. Before the moon was told apart from a sun, the second drew a day sky lit from
/// the moon's direction, with a sun's disc where the moon is and no stars.
#[test]
fn a_sunless_night_draws_the_night_sky() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        renderer.set_atmosphere(Some(AtmosphereSettings {
            // Wide enough that a sixty-four-pixel frame has a disc to see.
            moon_angular_diameter: 2.0,
            ..Default::default()
        }));
        let to_moon = up_at(8.0);
        let night = |renderer: &mut Renderer, with_sun: bool| {
            let mut world = World::new();
            world.spawn_bundle((
                Transform::from_xyz(0.0, 0.0, 0.0).looking_to(to_moon, Vec3::Y),
                Camera {
                    fov_y_radians: 30f32.to_radians(),
                    clear_color: [0.0, 0.0, 0.0, 1.0],
                    ..Default::default()
                },
            ));
            if with_sun {
                world.spawn_bundle((
                    Transform::default().looking_to(-up_at(-15.0), Vec3::Y),
                    DirectionalLight {
                        color: [1.0; 3],
                        intensity: 1.0,
                        ambient: [0.0; 3],
                        shadows: false,
                        sun: true,
                        ..Default::default()
                    },
                ));
            }
            world.spawn_bundle(moon_light(to_moon, !with_sun));
            render(renderer, &world)
        };
        let with_sun = night(&mut renderer, true);
        let sunless = night(&mut renderer, false);
        // The moon's disc is there and the sky around it is moonlit, not black.
        assert!(
            luminance(&sunless, SIZE / 2, SIZE / 2) > luminance(&sunless, SIZE / 8, SIZE / 8),
            "{tier:?}: the moon's disc should be in the middle of the frame",
        );
        assert_eq!(
            with_sun.rgba8, sunless.rgba8,
            "{tier:?}: a sunless night lit by the moon draws the sky of a night whose sun is down",
        );
    }
}

/// A floor and a block on it under a moon forty degrees up in the south, seen from above.
fn moonlit_block(renderer: &mut Renderer, shadows: bool) -> ImageData {
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle(moon_light(up_at(40.0), shadows));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    // Two metres on a side: its shadow reaches from z = 1 to about z = 3.4.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0).with_scale(Vec3::splat(2.0)),
        MeshRenderer {
            mesh: cube,
            material: grey,
        },
    ));
    render(renderer, &world)
}

/// With no sun, the moon's shadows fall: on the floor north of the block (+Z, away from the
/// moon) and not south of it, on both tiers, under the atmosphere as a night map has it.
#[test]
fn a_sunless_moon_casts_the_shadows() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        renderer.set_atmosphere(Some(AtmosphereSettings {
            moon_angular_diameter: 0.0,
            ..Default::default()
        }));
        let image = moonlit_block(&mut renderer, true);
        let plain = moonlit_block(&mut renderer, false);
        // 0.375 m a pixel at the floor: z = 2.2 is row 38, z = -2.2 row 26.
        let (shade, lit) = ((SIZE / 2, 38), (SIZE / 2, 26));
        let shadowed = luminance(&image, shade.0, shade.1);
        let open = luminance(&image, lit.0, lit.1);
        assert!(
            open > 1.5 * shadowed + 6.0,
            "{tier:?}: the floor behind the block should be in the moon's shadow: \
             open {open}, behind {shadowed}",
        );
        // And it is the moon's shadow that darkens it: without shadows the two are alike.
        let unshadowed = luminance(&plain, shade.0, shade.1);
        assert!(
            (unshadowed - luminance(&plain, lit.0, lit.1)).abs() < 6.0,
            "{tier:?}: without shadows the floor is lit alike on both sides: {unshadowed}",
        );
        assert!(
            unshadowed > 1.5 * shadowed + 6.0,
            "{tier:?}: the shadow should be the moon's: {unshadowed} vs {shadowed}",
        );
    }
}
