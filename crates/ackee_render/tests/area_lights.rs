//! Area lights, photometric profiles and colour temperature.
//!
//! Frames are rendered without tonemapping or bloom, so a pixel is the linear light value
//! (sRGB-encoded) and an illuminance can be checked against the arithmetic. Skips (passes with
//! a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, DiscLight, Exposure, MaterialDesc, MeshRenderer, PostSettings,
    RectLight, RenderError, Renderer, SpotLight, Tier,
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
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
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

/// A matte white floor at the origin seen from straight above, with no other light.
///
/// A Lambertian surface of albedo p under illuminance E reflects p·E/pi; Ackee's shading
/// folds the 1/pi in, so a white floor under `E` kilolux comes out at `E` in the frame.
fn floor_world(renderer: &mut Renderer) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(20.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 4.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            fov_y_radians: 60f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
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
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material,
        },
    ));
    world
}

/// The linear value at the middle of the frame.
fn centre(image: &ImageData) -> f32 {
    let c = f32::from(image.pixel(SIZE / 2, SIZE / 2)[0]) / 255.0;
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
fn a_rect_light_puts_the_analytic_illuminance_on_its_normal() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // A one-metre square panel two metres above the floor, facing straight down.
    //
    // Directly under the centre of a uniform rectangle, the cosine-weighted solid angle it
    // covers is four corner quadrants of the standard configuration factor: for a point below
    // the corner of a rectangle of sides A and B at distance h,
    //
    //   Omega = 1/2 [ A/sqrt(A²+h²) atan(B/sqrt(A²+h²)) + B/sqrt(B²+h²) atan(A/sqrt(B²+h²)) ]
    //
    // and the illuminance is the panel's luminance times that. The luminance is its power
    // over its area, into the hemisphere in front of it.
    let (half, height) = (0.5f32, 2.0f32);
    let lumens = 1000.0f32;
    let area = (2.0 * half) * (2.0 * half);
    let luminance = lumens / (std::f32::consts::PI * area);
    let quadrant = |a: f32, b: f32| {
        let ra = (a * a + height * height).sqrt();
        let rb = (b * b + height * height).sqrt();
        0.5 * (a / ra * (b / ra).atan() + b / rb * (a / rb).atan())
    };
    let expected = luminance * 4.0 * quadrant(half, half);
    // The renderer's unit is the kilolux, and the frame is that number for a white floor.
    let expected_units = expected / 1000.0;

    let mut world = floor_world(&mut renderer);
    world.spawn_bundle((
        Transform::from_xyz(0.0, height, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        RectLight {
            color: [1.0; 3],
            intensity: lumens,
            size: [2.0 * half, 2.0 * half],
            range: 50.0,
            two_sided: false,
            ..Default::default()
        },
    ));
    let got = centre(&render(&mut renderer, &world));
    assert!(
        (got - expected_units).abs() < expected_units * 0.12,
        "the formula says {expected_units} and the frame says {got}"
    );
}

#[test]
fn a_disc_light_lights_the_floor_and_a_one_sided_one_does_not_light_behind_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = floor_world(&mut renderer);
    let lit = world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        DiscLight {
            color: [1.0; 3],
            intensity: 2000.0,
            radius: 0.5,
            range: 50.0,
            two_sided: false,
            ..Default::default()
        },
    ));
    let facing = centre(&render(&mut renderer, &world));
    assert!(facing > 0.01, "a disc facing the floor lights it: {facing}");

    // Turned round: a one-sided disc shines away from the floor and leaves it dark.
    if let Some(transform) = world.get_mut::<Transform>(lit) {
        *transform = Transform::from_xyz(0.0, 2.0, 0.0).looking_to(Vec3::Y, Vec3::Z);
    }
    let away = centre(&render(&mut renderer, &world));
    assert!(
        away < facing / 8.0,
        "and turned round it does not: {facing} -> {away}"
    );

    // Two-sided, it lights the floor again.
    for light in world.query::<&mut DiscLight>() {
        light.two_sided = true;
    }
    let both = centre(&render(&mut renderer, &world));
    assert!(
        both > facing / 2.0,
        "a two-sided disc lights from the back as well: {both}"
    );
}

#[test]
fn a_warm_light_is_warm_and_6500_kelvin_is_the_colour_it_was() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = floor_world(&mut renderer);
    let lamp = world.spawn_bundle((
        Transform::from_xyz(0.0, 2.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        ackee_render::PointLight {
            color: [1.0; 3],
            intensity: 3000.0,
            range: 50.0,
            shadows: false,
            ..Default::default()
        },
    ));
    let neutral = render(&mut renderer, &world);
    let pixel = neutral.pixel(SIZE / 2, SIZE / 2);
    assert!(
        pixel[0].abs_diff(pixel[2]) <= 2,
        "a light at 6500 K is the colour it was written: {pixel:?}"
    );

    if let Some(light) = world.get_mut::<ackee_render::PointLight>(lamp) {
        light.temperature = 2700.0;
    }
    let warm = render(&mut renderer, &world);
    let pixel = warm.pixel(SIZE / 2, SIZE / 2);
    assert!(
        pixel[0] > pixel[2] + 20,
        "and a tungsten lamp is orange: {pixel:?}"
    );

    if let Some(light) = world.get_mut::<ackee_render::PointLight>(lamp) {
        light.temperature = 12000.0;
    }
    let cool = render(&mut renderer, &world);
    let pixel = cool.pixel(SIZE / 2, SIZE / 2);
    assert!(
        pixel[2] > pixel[0] + 10,
        "and a cold one is blue: {pixel:?}"
    );
}

#[test]
fn a_photometric_profile_shapes_the_cone() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // A profile that is dark on the axis and bright at thirty degrees off it: a ring light.
    // Straight under the lamp the floor should be darker with the profile than without.
    let ies = ring_profile();
    let layer = renderer
        .photometric_profile(&ies)
        .expect("the atlas is empty");

    let mut world = floor_world(&mut renderer);
    let lamp = world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 0.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        SpotLight {
            color: [1.0; 3],
            intensity: 4000.0,
            range: 50.0,
            inner_angle: 50f32.to_radians(),
            outer_angle: 60f32.to_radians(),
            shadows: false,
            ..Default::default()
        },
    ));
    let plain = centre(&render(&mut renderer, &world));
    assert!(plain > 0.01, "the plain cone lights the floor: {plain}");

    if let Some(light) = world.get_mut::<SpotLight>(lamp) {
        light.profile = Some(layer);
    }
    let shaped = centre(&render(&mut renderer, &world));
    assert!(
        shaped < plain / 2.0,
        "and the ring profile leaves the middle dark: {plain} -> {shaped}"
    );
    // The peak is where the file says: thirty degrees off the axis, which at three metres is
    // about 1.7 metres out. The frame is 2 * 4 * tan(30) metres across the middle at the
    // floor, so that is about half way to the edge.
    let brightest = (0..SIZE)
        .map(|x| render_pixel(&render(&mut renderer, &world), x))
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(x, _)| x as f32)
        .unwrap_or(0.0);
    assert!(
        (brightest - SIZE as f32 / 2.0).abs() > 6.0,
        "the profile peaks off the axis, at x = {brightest}"
    );
}

fn render_pixel(image: &ImageData, x: u32) -> f32 {
    f32::from(image.pixel(x, SIZE / 2)[0])
}

/// A rotationally symmetric IES file that is dark on the axis and peaks at thirty degrees.
fn ring_profile() -> ackee_asset::ies::IesProfile {
    let angles: Vec<f32> = (0..=18).map(|i| i as f32 * 10.0).collect();
    let values: Vec<String> = angles
        .iter()
        .map(|a| {
            format!(
                "{:.3}",
                (1.0 - (a - 30.0f32).abs() / 30.0).max(0.01) * 1000.0
            )
        })
        .collect();
    let text = format!(
        "IESNA:LM-63-2002\nTILT=NONE\n1 1000 1 19 1 1 2 0 0 0\n1 1 100\n{}\n0\n{}\n",
        angles
            .iter()
            .map(|a| format!("{a:.1}"))
            .collect::<Vec<_>>()
            .join(" "),
        values.join(" ")
    );
    ackee_asset::ies::parse_ies(&text).expect("the test file parses")
}
