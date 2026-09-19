//! Point, spot and several directional lights.
//!
//! Frames are rendered without tonemapping or bloom, so pixels are the linear light values
//! (sRGB-encoded), and a light's units can be checked. Skips (passes with a message) when no
//! GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, PointLight, PostSettings, RenderError,
    Renderer, SpotLight, Tier,
};
use ackee_scene::Transform;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(mut renderer) => {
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

/// A dark world: a matte grey 40 m floor seen from 10 m straight above (field of view 90
/// degrees, so pixel x covers world x = (x - 32) / 3.2), and a sun with no light, unless
/// `sun` gives one.
fn floor_world(renderer: &mut Renderer, sun: Option<DirectionalLight>) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 90f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        sun.unwrap_or(DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        }),
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world
}

/// The red channel at a pixel, decoded from sRGB to linear.
fn linear(image: &ImageData, x: u32, y: u32) -> f32 {
    let c = f32::from(image.pixel(x, y)[0]) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

#[test]
fn point_lights_follow_the_inverse_square_law_and_end_at_their_range() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // 0.4 kilolux at 1 m: 400 candela, spread over a sphere.
    let lumens = 400.0 * 4.0 * std::f32::consts::PI;
    let lit_from = |renderer: &mut Renderer, height: f32| {
        let mut world = floor_world(renderer, None);
        world.spawn_bundle((
            Transform::from_xyz(0.0, height, 0.0),
            PointLight {
                color: [1.0; 3],
                intensity: lumens,
                range: 100.0,
                shadows: false,
                ..Default::default()
            },
        ));
        render(renderer, &world)
    };
    let near = lit_from(&mut renderer, 1.0);
    let far = lit_from(&mut renderer, 2.0);
    // A matte surface lit head-on reflects albedo * illuminance.
    let (a, b) = (linear(&near, 32, 32), linear(&far, 32, 32));
    assert!((a - 0.5 * 0.4).abs() < 0.02, "0.4 kilolux on 50% grey: {a}");
    assert!(
        (a / b - 4.0).abs() < 0.3,
        "twice as far, a quarter of the light: {a} / {b}"
    );
    assert!(linear(&near, 38, 32) < a, "falls off away from the light");
    assert_eq!(renderer.stats().local_lights, 1);

    // With a 3 m range, the floor 4 m away gets nothing.
    let mut world = floor_world(&mut renderer, None);
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 0.0),
        PointLight {
            color: [1.0; 3],
            intensity: lumens,
            range: 3.0,
            shadows: false,
            ..Default::default()
        },
    ));
    let ranged = render(&mut renderer, &world);
    assert!(linear(&ranged, 32, 32) > 0.1);
    assert_eq!(
        ranged.pixel(32 + 13, 32)[..3],
        [0, 0, 0],
        "beyond the range"
    );
}

#[test]
fn spot_lights_light_a_cone() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut world = floor_world(&mut renderer, None);
    // 4 m up, pointing down: full strength within 10 degrees (0.7 m), nothing past 20 (1.46 m).
    world.spawn_bundle((
        Transform::from_xyz(0.0, 4.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        SpotLight {
            color: [1.0; 3],
            intensity: 3000.0,
            range: 20.0,
            inner_angle: 10f32.to_radians(),
            outer_angle: 20f32.to_radians(),
            shadows: false,
            ..Default::default()
        },
    ));
    let image = render(&mut renderer, &world);
    let center = linear(&image, 32, 32);
    // 3000 cd at 4 m: 0.1875 kilolux on 50% grey.
    assert!((center - 0.09375).abs() < 0.01, "{center}");
    // 1 m out (x = 35) is inside the soft edge; 2 m out (x = 38) is outside the cone.
    let edge = linear(&image, 35, 32);
    assert!(edge > 0.0 && edge < center, "{edge} vs {center}");
    assert_eq!(image.pixel(39, 32)[..3], [0, 0, 0], "outside the cone");
}

#[test]
fn directional_lights_add_up_and_the_shadowed_one_is_the_main_light() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let sun = |intensity, ambient: [f32; 3], shadows| DirectionalLight {
        color: [1.0; 3],
        intensity,
        ambient,
        shadows,
        ..Default::default()
    };
    let world = floor_world(&mut renderer, Some(sun(0.4, [0.0; 3], false)));
    let one = render(&mut renderer, &world);
    let mut world = floor_world(&mut renderer, Some(sun(0.2, [0.0; 3], false)));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        sun(0.2, [0.0; 3], false),
    ));
    let two = render(&mut renderer, &world);
    assert!((linear(&one, 32, 32) - linear(&two, 32, 32)).abs() < 0.005);

    // Ambient light comes from the main light: the first with shadows.
    let mut world = floor_world(&mut renderer, Some(sun(0.0, [0.0; 3], false)));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        sun(0.0, [0.4, 0.4, 0.4], true),
    ));
    let ambient = linear(&render(&mut renderer, &world), 32, 32);
    assert!(
        ambient > 0.05,
        "the shadowed light's ambient light: {ambient}"
    );
}

#[test]
fn lights_outside_the_view_are_skipped_and_tiers_agree() {
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut world = floor_world(&mut renderer, None);
    for i in 0..20 {
        world.spawn_bundle((
            Transform::from_xyz(i as f32 - 10.0, 1.0, (i % 5) as f32 - 2.0),
            PointLight {
                color: [1.0, 0.5 + 0.02 * i as f32, 0.3],
                intensity: 2000.0,
                range: 4.0,
                shadows: false,
                ..Default::default()
            },
        ));
    }
    world.spawn_bundle((
        Transform::from_xyz(0.0, 50.0, 0.0),
        PointLight {
            range: 5.0,
            ..Default::default()
        },
    ));
    let full = render(&mut renderer, &world);
    assert_eq!(
        renderer.stats().local_lights,
        20,
        "the light above the camera is skipped"
    );
    let full_tier = renderer.caps().tier == Tier::Full;
    renderer.set_tier(Tier::Downlevel).unwrap();
    let downlevel = render(&mut renderer, &world);
    assert!(full.rgba8 == downlevel.rgba8);
    if full_tier {
        renderer.set_tier(Tier::Full).unwrap();
    }
}
