//! Cascaded shadows for the main light, and spot and point light shadows.
//!
//! Each check renders a scene with shadows on and off and compares: any pixel that differs is
//! shadow. Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::shadows::{
    DOWNLEVEL_CASCADES, DOWNLEVEL_LOCAL_SHADOWS, FULL_CASCADES, FULL_LOCAL_SHADOWS, SHADOW_DISTANCE,
};
use ackee_render::{
    Camera, DirectionalLight, GpuMesh, Material, MaterialDesc, MeshRenderer, PointLight,
    RenderError, Renderer, SpotLight, Tier,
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

struct Assets {
    floor: Handle<GpuMesh>,
    cube: Handle<GpuMesh>,
    grey: Handle<Material>,
}

fn assets(renderer: &mut Renderer) -> Assets {
    Assets {
        floor: renderer.upload_mesh(&MeshData::plane(400.0, 1.0)),
        cube: renderer.upload_mesh(&MeshData::cube(1.0)),
        grey: renderer.create_material(MaterialDesc {
            base_color: [0.6, 0.6, 0.6, 1.0],
            roughness: 1.0,
            ..Default::default()
        }),
    }
}

fn spawn_floor(world: &mut World, assets: &Assets) {
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: assets.floor,
            material: assets.grey,
        },
    ));
}

fn spawn_cube(world: &mut World, assets: &Assets, position: Vec3, size: f32) {
    world.spawn_bundle((
        Transform::from_translation(position).with_scale(Vec3::splat(size)),
        MeshRenderer {
            mesh: assets.cube,
            material: assets.grey,
        },
    ));
}

/// Pixels darker in `shadowed` than in `lit` by at least 20 levels per channel on average.
fn darker(shadowed: &ImageData, lit: &ImageData) -> usize {
    shadowed
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(lit.rgba8.as_chunks::<4>().0)
        .filter(|(s, l)| {
            let b = |p: &[u8; 4]| p[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
            b(s) + 60 <= b(l)
        })
        .count()
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A camera 12 m up looking at `target` on the floor, a sun straight overhead (with shadows if
/// `shadows`), and a 4 m cube floating 6 m above `target`.
fn sun_scene(renderer: &mut Renderer, assets: &Assets, target: Vec3, shadows: bool) -> ImageData {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 12.0, 0.0).looking_at(target, Vec3::Y),
        Camera {
            far: 400.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.05, -1.0, 0.0), Vec3::Z),
        DirectionalLight {
            shadows,
            ..Default::default()
        },
    ));
    spawn_floor(&mut world, assets);
    spawn_cube(&mut world, assets, target + Vec3::Y * 6.0, 4.0);
    render(renderer, &world)
}

#[test]
fn cascades_cast_far_shadows_up_to_the_shadow_distance() {
    let Some(mut renderer) = headless_renderer(320, 180) else {
        return;
    };
    let assets = assets(&mut renderer);
    for (distance, expect_shadow) in [
        (8.0, true),
        (40.0, true),
        (SHADOW_DISTANCE * 0.9, true),
        (SHADOW_DISTANCE * 1.5, false),
    ] {
        let target = Vec3::new(0.0, 0.0, -distance);
        let shadowed = sun_scene(&mut renderer, &assets, target, true);
        let cascades = renderer.stats().shadow_cascades as usize;
        let lit = sun_scene(&mut renderer, &assets, target, false);
        let pixels = darker(&shadowed, &lit);
        if expect_shadow {
            assert!(pixels > 3, "a shadow {distance} m away: {pixels} pixels");
        } else {
            assert_eq!(pixels, 0, "no shadow {distance} m away");
        }
        let expected = match renderer.caps().tier {
            Tier::Full => FULL_CASCADES,
            Tier::Downlevel => DOWNLEVEL_CASCADES,
        };
        assert_eq!(cascades, expected);
    }
}

/// A camera 10 m above the origin looking down, an unlit sky, the floor and a 1 m cube at
/// `occluder`, lit by `light` spawned by the closure.
fn local_scene(
    renderer: &mut Renderer,
    assets: &Assets,
    occluder: Vec3,
    light: impl FnOnce(&mut World),
) -> ImageData {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 60f32.to_radians(),
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    spawn_floor(&mut world, assets);
    spawn_cube(&mut world, assets, occluder, 1.0);
    light(&mut world);
    render(renderer, &world)
}

#[test]
fn spot_lights_cast_shadows() {
    let Some(mut renderer) = headless_renderer(128, 128) else {
        return;
    };
    let assets = assets(&mut renderer);
    let spot = |shadows| {
        move |world: &mut World| {
            world.spawn_bundle((
                Transform::from_xyz(0.0, 4.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
                SpotLight {
                    intensity: 20_000.0,
                    range: 10.0,
                    inner_angle: 30f32.to_radians(),
                    outer_angle: 40f32.to_radians(),
                    shadows,
                    ..Default::default()
                },
            ));
        }
    };
    let occluder = Vec3::new(0.0, 2.0, 0.0);
    let shadowed = local_scene(&mut renderer, &assets, occluder, spot(true));
    assert_eq!(renderer.stats().local_shadows, 1);
    let lit = local_scene(&mut renderer, &assets, occluder, spot(false));
    // The cube hides the floor below it from the camera, so the shadow shows as a ring.
    assert!(darker(&shadowed, &lit) > 40, "{}", darker(&shadowed, &lit));
    // Far from the cube the floor is unchanged, to the last level of a channel: that far out
    // the floor is all but black, and Metal on an M2 rounds one channel of it a level apart
    // between the two frames (Phase 100A2).
    let (far_shadowed, far_lit) = (shadowed.pixel(64, 8), lit.pixel(64, 8));
    assert!(
        far_shadowed
            .iter()
            .zip(far_lit)
            .all(|(a, b)| a.abs_diff(b) <= 1),
        "{far_shadowed:?} against {far_lit:?}"
    );
}

#[test]
fn point_lights_cast_shadows_on_every_side() {
    let Some(mut renderer) = headless_renderer(128, 128) else {
        return;
    };
    let assets = assets(&mut renderer);
    let point = |shadows| {
        move |world: &mut World| {
            world.spawn_bundle((
                Transform::from_xyz(0.0, 1.0, 0.0),
                PointLight {
                    intensity: 40_000.0,
                    range: 12.0,
                    shadows,
                    ..Default::default()
                },
            ));
        }
    };
    // Beside the light: the floor behind it (at x = 3) is seen from the light's +X face.
    for occluder in [
        Vec3::new(1.5, 0.5, 0.0),
        Vec3::new(-1.5, 0.5, 0.0),
        Vec3::new(0.0, 0.5, 1.5),
    ] {
        let shadowed = local_scene(&mut renderer, &assets, occluder, point(true));
        let lit = local_scene(&mut renderer, &assets, occluder, point(false));
        let pixels = darker(&shadowed, &lit);
        assert!(
            pixels > 20,
            "a shadow behind the cube at {occluder}: {pixels}"
        );
    }
}

#[test]
fn the_nearest_shadowed_lights_get_the_tier_s_shadow_budget() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    let assets = assets(&mut renderer);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 20.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera::default(),
    ));
    spawn_floor(&mut world, &assets);
    for i in 0..12 {
        world.spawn_bundle((
            Transform::from_xyz(i as f32 - 6.0, 3.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
            SpotLight {
                shadows: true,
                ..Default::default()
            },
        ));
    }
    let full = renderer.caps().tier == Tier::Full;
    if full {
        renderer.render_world(&world).unwrap();
        assert_eq!(renderer.stats().local_shadows as usize, FULL_LOCAL_SHADOWS);
        renderer.set_tier(Tier::Downlevel).unwrap();
    }
    renderer.render_world(&world).unwrap();
    assert_eq!(
        renderer.stats().local_shadows as usize,
        DOWNLEVEL_LOCAL_SHADOWS
    );
    if full {
        renderer.set_tier(Tier::Full).unwrap();
    }
}
