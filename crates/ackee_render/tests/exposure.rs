//! The physical camera and auto-exposure.
//!
//! The scene is an 18 % grey card filling the frame under a known illuminance, which is the
//! one case where what the image should read is arithmetic rather than opinion. Skips (passes
//! with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_core::{FixedTime, Time};
use ackee_ecs::World;
use ackee_render::{
    AutoExposure, Camera, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PhysicalCamera,
    PostSettings, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

/// The GPU tests take turns: several renderers metering at once is several devices.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// An 18 % grey card filling the frame, lit straight down by `illuminance` lux.
///
/// A Lambertian surface of albedo p under illuminance E has luminance p·E/π, and that is the
/// number the meter should be reading.
fn grey_card_world(renderer: &mut Renderer, illuminance: f32) -> World {
    let card = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.18, 0.18, 0.18, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.insert_resource(Time::default());
    world.insert_resource(FixedTime::default());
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
        DirectionalLight {
            // The renderer's unit is the kilolux.
            intensity: illuminance / 1000.0,
            color: [1.0; 3],
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: card,
            material,
        },
    ));
    world
}

/// The red channel at the middle of the frame, decoded from sRGB to linear.
fn centre(image: &ImageData) -> f32 {
    let c = f32::from(image.pixel(32, 32)[0]) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Renders `frames` frames of a world whose clock ticks at 1/60, and reads the middle pixel.
///
/// The clock matters: adaptation is advanced by the frame's delta, so a world whose `Time`
/// never moves is a meter that only ever snaps on its first frame.
fn metered(renderer: &mut Renderer, world: &mut World, frames: u32) -> f32 {
    for _ in 0..frames {
        if let Some(time) = world.resource_mut::<Time>() {
            time.update_with_delta(std::time::Duration::from_secs_f64(1.0 / 60.0));
        }
        renderer.render_world(world).unwrap();
    }
    centre(&renderer.read_pixels().unwrap())
}

fn auto_settings() -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        // No tonemapping: the pixel is then the linear value the exposure produced, which is
        // the number the test is about.
        tonemapping: false,
        exposure: Exposure::Auto(AutoExposure::default()),
        ..Default::default()
    }
}

#[test]
fn a_grey_card_meters_to_middle_grey_on_both_tiers() {
    for tier in [Tier::Full, Tier::Downlevel] {
        let _guard = gpu_lock();
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        // 1000 lux is a bright overcast day; the card's luminance is 0.18 * 1000 / pi.
        // The first metered frame after a reset snaps to its target rather than adapting from
        // nothing, so two frames are enough to see where the meter lands.
        renderer.set_post_settings(auto_settings());
        let mut world = grey_card_world(&mut renderer, 1000.0);
        let value = metered(&mut renderer, &mut world, 2);
        assert!(
            (value - 0.18).abs() < 0.02,
            "{tier:?}: an 18 % card reads {value}, not middle grey"
        );

        // Four times the light is two stops, and the meter takes them back out -- this time
        // by adapting, over four seconds of frames, rather than by snapping.
        let mut brighter = grey_card_world(&mut renderer, 4000.0);
        let value = metered(&mut renderer, &mut brighter, 240);
        assert!(
            (value - 0.18).abs() < 0.02,
            "{tier:?}: four times the light still reads {value}"
        );
    }
}

/// Phase 32a: the eye adapts by real time, so a paused game whose light changed (or a pause
/// menu over a scene that was still adapting) settles as it would have unpaused, rather than
/// freezing at whatever exposure the pause caught.
#[test]
fn a_paused_clock_still_adapts_the_exposure() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_post_settings(auto_settings());
    let mut world = grey_card_world(&mut renderer, 1000.0);
    metered(&mut renderer, &mut world, 2);
    let mut brighter = grey_card_world(&mut renderer, 4000.0);
    brighter.resource_mut::<Time>().unwrap().set_paused(true);
    let value = metered(&mut renderer, &mut brighter, 240);
    assert_eq!(brighter.resource::<Time>().unwrap().elapsed_secs(), 0.0);
    assert!(
        (value - 0.18).abs() < 0.02,
        "paused, four times the light reads {value}: the meter stopped with the game"
    );
}

#[test]
fn a_physical_camera_exposes_by_its_settings() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Physical,
        ..Default::default()
    });
    let mut world = grey_card_world(&mut renderer, 1000.0);
    // A camera set for the light there is: EV100 of the card's luminance.
    let luminance = 0.18 * 1000.0 / std::f32::consts::PI;
    let physical = PhysicalCamera {
        aperture: 4.0,
        // N² / t × 100 / S = the EV the scene meters at.
        shutter: 16.0 / ackee_render::ev100_from_luminance(luminance).exp2(),
        iso: 100.0,
        ..Default::default()
    };
    for camera in world.query::<&mut Camera>() {
        camera.physical = Some(physical);
    }
    let value = metered(&mut renderer, &mut world, 1);
    let expected = luminance * physical.exposure();
    assert!(
        (value - expected).abs() < 0.01,
        "the card reads {value}, the camera's settings say {expected}"
    );

    // Two stops of compensation is four times the image.
    for camera in world.query::<&mut Camera>() {
        camera.physical = Some(PhysicalCamera {
            exposure_compensation: 2.0,
            ..physical
        });
    }
    let brighter = metered(&mut renderer, &mut world, 1);
    assert!(
        (brighter / value - 4.0).abs() < 0.2,
        "two stops of compensation gave {}x, not 4x",
        brighter / value
    );
}

#[test]
fn auto_exposure_converges_to_the_same_value_every_run() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // Two seconds at 1/60, from a reset, twice: a replay stepped at a fixed rate must settle
    // on the same exposure, because adaptation is advanced by the step and nothing else.
    let mut run = || {
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            tonemapping: false,
            exposure: Exposure::Auto(AutoExposure {
                // Slow enough that it has to walk there rather than arrive.
                speed_up: 2.0,
                speed_down: 2.0,
                ..Default::default()
            }),
            ..Default::default()
        });
        let mut world = grey_card_world(&mut renderer, 20000.0);
        metered(&mut renderer, &mut world, 120)
    };
    let first = run();
    let second = run();
    assert!(
        (first - second).abs() < 1e-6,
        "two runs of the same 120 frames gave {first} and {second}"
    );
    assert!(
        (first - 0.18).abs() < 0.02,
        "two seconds is long enough to converge, got {first}"
    );
}

#[test]
fn a_lens_and_a_sensor_decide_the_field_of_view() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        ..Default::default()
    });
    // A 2 m card at 10 m: a long lens fills the frame with it, a wide one does not.
    let card = renderer.upload_mesh(&MeshData::plane(2.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [1.0; 4],
        ..Default::default()
    });
    let mut world = World::new();
    world.insert_resource(Time::default());
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            physical: Some(PhysicalCamera {
                focal_length: 200.0,
                ..Default::default()
            }),
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight {
            intensity: 3.0,
            ambient: [0.2; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: card,
            material,
        },
    ));
    renderer.render_world(&world).unwrap();
    let long = renderer.read_pixels().unwrap();
    assert!(
        centre(&long) > 0.01 && f32::from(long.pixel(2, 32)[0]) > 10.0,
        "a 200 mm lens fills the frame with a 2 m card at 10 m"
    );

    for camera in world.query::<&mut Camera>() {
        camera.physical = Some(PhysicalCamera {
            focal_length: 12.0,
            ..Default::default()
        });
    }
    renderer.render_world(&world).unwrap();
    let wide = renderer.read_pixels().unwrap();
    assert!(centre(&wide) > 0.01, "the card is still in the middle");
    assert!(
        f32::from(wide.pixel(2, 32)[0]) < 10.0,
        "and a 12 mm lens leaves the edges empty"
    );
}
