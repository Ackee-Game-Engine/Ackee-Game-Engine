//! Image-based lighting and the skybox.
//!
//! Environments here are built from small generated sky images, so the checks know which way
//! each color lies. Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::environment::{Environment, EnvironmentSettings, HdrImage};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, Tier,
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

/// An environment from an equirectangular sky that `radiance` fills per direction.
fn environment(radiance: impl Fn(Vec3) -> [f32; 3]) -> Environment {
    let (width, height) = (64u32, 32u32);
    let mut rgb = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        let latitude =
            std::f32::consts::FRAC_PI_2 - (y as f32 + 0.5) / height as f32 * std::f32::consts::PI;
        for x in 0..width {
            let longitude = ((x as f32 + 0.5) / width as f32 - 0.5) * std::f32::consts::TAU;
            // -Z at the center column, as `HdrImage::sample` reads it.
            let direction = Vec3::new(
                latitude.cos() * longitude.sin(),
                latitude.sin(),
                -latitude.cos() * longitude.cos(),
            );
            rgb.push(radiance(direction));
        }
    }
    let image = HdrImage { width, height, rgb };
    Environment::from_equirectangular(
        &image,
        EnvironmentSettings {
            skybox_size: 32,
            specular_size: 32,
            specular_mips: 5,
            samples: 64,
        },
    )
}

/// White above the horizon, black below.
fn daylight() -> Environment {
    environment(|d| if d.y > 0.0 { [1.0; 3] } else { [0.0; 3] })
}

fn pixel(image: &ImageData, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * image.width + x) * 4) as usize;
    image.rgba8[i..i + 4].try_into().unwrap()
}

fn brightness(p: [u8; 4]) -> u32 {
    p[..3].iter().map(|&c| u32::from(c)).sum()
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A camera at `eye` looking at `target`, an unlit main light, and a floor with `material`.
fn floor_scene(renderer: &mut Renderer, material: MaterialDesc, eye: Vec3, target: Vec3) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(eye).looking_at(target, Vec3::Y),
        Camera::default(),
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
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let material = renderer.create_material(material);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world
}

fn grey() -> MaterialDesc {
    MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    }
}

#[test]
fn the_environment_lights_a_scene_without_lights() {
    let Some(mut renderer) = headless_renderer(96, 64) else {
        return;
    };
    let world = floor_scene(&mut renderer, grey(), Vec3::new(0.0, 4.0, 4.0), Vec3::ZERO);
    let dark = render(&mut renderer, &world);
    assert!(
        brightness(pixel(&dark, 48, 32)) < 10,
        "no light, no ambient: black floor"
    );

    renderer.set_environment(Some(&daylight()));
    assert!(renderer.has_environment());
    let lit = render(&mut renderer, &world);
    let center = brightness(pixel(&lit, 48, 32));
    assert!(center > 150, "the sky lights the floor: {center}");

    renderer.set_environment_intensity(0.25);
    let dimmer = brightness(pixel(&render(&mut renderer, &world), 48, 32));
    assert!(
        dimmer + 40 < center,
        "intensity scales the light: {dimmer} vs {center}"
    );
}

#[test]
fn the_sky_shows_behind_geometry_the_right_way_up() {
    let Some(mut renderer) = headless_renderer(64, 64) else {
        return;
    };
    renderer.set_environment(Some(&environment(|d| {
        if d.y > 0.0 {
            [1.0, 0.6, 0.2]
        } else {
            [0.0, 0.0, 0.05]
        }
    })));
    let view = |renderer: &mut Renderer, forward: Vec3, up: Vec3| {
        let mut world = World::new();
        world.spawn_bundle((
            Transform::default().looking_to(forward, up),
            Camera::default(),
        ));
        render(renderer, &world)
    };
    let up = view(&mut renderer, Vec3::Y, Vec3::Z);
    let down = view(&mut renderer, Vec3::NEG_Y, Vec3::Z);
    let [r, g, b, _] = pixel(&up, 32, 32);
    assert!(
        r > 200 && g > 100 && b < g,
        "looking up sees the orange sky: {r} {g} {b}"
    );
    assert!(
        brightness(pixel(&down, 32, 32)) < 60,
        "looking down sees the dark ground"
    );

    // Level at the horizon: the upper half is sky, the lower half ground.
    let horizon = view(&mut renderer, Vec3::NEG_Z, Vec3::Y);
    assert!(brightness(pixel(&horizon, 32, 8)) > 300);
    assert!(brightness(pixel(&horizon, 32, 56)) < 60);

    // Geometry covers the sky: the floor, lit by the sky above it, is dimmer than the sky.
    let world = floor_scene(
        &mut renderer,
        grey(),
        Vec3::new(0.0, 2.0, 0.5),
        Vec3::new(0.0, 0.0, -0.5),
    );
    let floor = brightness(pixel(&render(&mut renderer, &world), 32, 32));
    let sky = brightness(pixel(&up, 32, 32));
    assert!(floor > 60 && floor + 100 < sky, "floor {floor}, sky {sky}");
}

/// A mirror floor seen from above: the sky is red towards +X and blue towards -X, so the right
/// of the image reflects red and the left blue.
fn mirror(renderer: &mut Renderer) -> ImageData {
    renderer.set_environment(Some(&environment(|d| {
        if d.x > 0.0 {
            [2.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 2.0]
        }
    })));
    let world = floor_scene(
        renderer,
        MaterialDesc {
            base_color: [1.0; 4],
            metallic: 1.0,
            roughness: 0.05,
            ..Default::default()
        },
        Vec3::new(0.0, 3.0, 3.0),
        Vec3::new(0.0, 0.0, -1.0),
    );
    render(renderer, &world)
}

#[test]
fn a_mirror_reflects_the_sky() {
    let Some(mut renderer) = headless_renderer(96, 64) else {
        return;
    };
    let image = mirror(&mut renderer);
    let [lr, _, lb, _] = pixel(&image, 16, 48);
    let [rr, _, rb, _] = pixel(&image, 80, 48);
    assert!(lb > lr + 80, "the left reflects blue: {lr} {lb}");
    assert!(rr > rb + 80, "the right reflects red: {rr} {rb}");

    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join("environment_mirror.png"))
            .unwrap();
    }
}

#[test]
fn tiers_shade_the_environment_alike() {
    let Some(mut renderer) = headless_renderer(96, 64) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: the GPU has no Full tier to compare");
        return;
    }
    let full = mirror(&mut renderer);
    renderer.set_tier(Tier::Downlevel).unwrap();
    let downlevel = mirror(&mut renderer);
    let differing = full
        .rgba8
        .iter()
        .zip(&downlevel.rgba8)
        .filter(|(a, b)| a.abs_diff(**b) > 2)
        .count();
    assert_eq!(differing, 0, "Full and Downlevel images differ");
}

#[test]
fn removing_the_environment_restores_the_frame() {
    let Some(mut renderer) = headless_renderer(96, 64) else {
        return;
    };
    let mut world = floor_scene(&mut renderer, grey(), Vec3::new(0.0, 4.0, 4.0), Vec3::ZERO);
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.3, -1.0, 0.2), Vec3::Z),
        DirectionalLight::default(),
    ));
    let before = render(&mut renderer, &world);
    renderer.set_environment(Some(&daylight()));
    let with = render(&mut renderer, &world);
    assert_ne!(before.rgba8, with.rgba8);
    renderer.set_environment(None);
    assert!(!renderer.has_environment());
    assert_eq!(render(&mut renderer, &world).rgba8, before.rgba8);
}
