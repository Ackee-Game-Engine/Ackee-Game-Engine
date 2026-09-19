//! Subsurface scattering: light that goes into a surface and comes out somewhere else.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DiffusionProfile, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PostSettings,
    RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 128;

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

/// A white sphere lit hard from the left, so that the frame has a terminator across it. The
/// camera is close, so a millimeter of scattering is several pixels.
fn wax_world(renderer: &mut Renderer, profile: Option<DiffusionProfile>) -> World {
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.04, 64, 32));
    let material = renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness: 0.9,
        metallic: 0.0,
        subsurface: profile,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.12).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            near: 0.01,
            far: 10.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        // Straight from the left: the right half of the sphere is in shadow.
        Transform::default().looking_to(Vec3::X, Vec3::Y),
        DirectionalLight {
            intensity: 0.2,
            color: [1.0; 3],
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: sphere,
            material,
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

#[test]
fn a_lit_edge_bleeds_red_into_the_shadow_side_of_a_wax_sphere() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = wax_world(&mut renderer, None);
    let plain = render(&mut renderer, &world);

    // A profile whose red gets much further than its blue, which is what makes the bleed red.
    let world = wax_world(
        &mut renderer,
        Some(DiffusionProfile {
            scattering_distance: [6.0, 2.0, 1.0],
            scattering_color: [1.0, 0.45, 0.3],
            ..DiffusionProfile::default()
        }),
    );
    let waxy = render(&mut renderer, &world);

    // The terminator: where the plain sphere goes dark. Walk the middle row to find it.
    let row = SIZE / 2;
    let lit = |image: &ImageData, x: u32| i32::from(image.pixel(x, row)[0]);
    let terminator = (0..SIZE)
        .find(|&x| lit(&plain, x) > 8)
        .map(|first| {
            (first..SIZE)
                .find(|&x| lit(&plain, x) <= 8)
                .unwrap_or(SIZE - 1)
        })
        .expect("the sphere is lit somewhere");
    assert!(
        terminator > 4 && terminator < SIZE - 4,
        "the terminator is on screen at {terminator}"
    );

    // A few pixels past it, into the shadow: plain wax is black there and scattering wax is
    // not, because light that entered on the lit side came out here.
    let past = terminator + 3;
    assert!(
        lit(&plain, past) <= 8,
        "the plain sphere is dark past the terminator: {}",
        lit(&plain, past)
    );
    assert!(
        lit(&waxy, past) > lit(&plain, past) + 3,
        "and the scattering one is not: {} vs {}",
        lit(&plain, past),
        lit(&waxy, past)
    );

    // And what bled is red: the profile's red reaches further than its blue.
    let pixel = waxy.pixel(past, row);
    assert!(pixel[0] > pixel[2], "the bleed is red, not grey: {pixel:?}");
}

#[test]
fn a_scene_with_no_profiles_is_untouched() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let world = wax_world(&mut renderer, None);
    let once = render(&mut renderer, &world);
    let twice = render(&mut renderer, &world);
    assert_eq!(
        once.rgba8, twice.rgba8,
        "a frame with nothing scattering is the same frame every time"
    );
    assert!(
        renderer.diffusion_profiles().is_empty(),
        "and no profile was taken"
    );
}

#[test]
fn a_back_lit_leaf_is_brighter_than_an_unlit_one() {
    for tier in [Tier::Full, Tier::Downlevel] {
        let _guard = gpu_lock();
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        // A flat quad facing the camera with the light behind it: `n . l` is negative, so
        // nothing direct reaches it and only what came through can light it.
        let leaf = renderer.upload_mesh(&MeshData::plane(0.6, 1.0));
        let world_for = |renderer: &mut Renderer, profile: Option<DiffusionProfile>| {
            let material = renderer.create_material(MaterialDesc {
                base_color: [0.3, 0.6, 0.2, 1.0],
                roughness: 0.9,
                subsurface: profile,
                ..Default::default()
            });
            let mut world = World::new();
            world.spawn_bundle((
                Transform::from_xyz(0.0, 1.0, 0.0).looking_at(Vec3::ZERO, Vec3::Z),
                Camera {
                    fov_y_radians: 45f32.to_radians(),
                    clear_color: [0.0, 0.0, 0.0, 1.0],
                    ..Default::default()
                },
            ));
            world.spawn_bundle((
                // Shining upward: the quad faces +Y, so the light is behind it.
                Transform::default().looking_to(Vec3::Y, Vec3::Z),
                DirectionalLight {
                    intensity: 0.5,
                    color: [1.0; 3],
                    ambient: [0.0; 3],
                    shadows: false,
                    ..Default::default()
                },
            ));
            world.spawn_bundle((
                Transform::default(),
                MeshRenderer {
                    mesh: leaf,
                    material,
                },
            ));
            world
        };

        let world = world_for(&mut renderer, None);
        let opaque = render(&mut renderer, &world);
        let world = world_for(&mut renderer, Some(DiffusionProfile::leaf()));
        let translucent = render(&mut renderer, &world);

        let middle = |image: &ImageData| i32::from(image.pixel(SIZE / 2, SIZE / 2)[1]);
        assert!(
            middle(&opaque) < 8,
            "{tier:?}: a back-lit opaque quad is dark, got {}",
            middle(&opaque)
        );
        assert!(
            middle(&translucent) > middle(&opaque) + 8,
            "{tier:?}: and a back-lit leaf glows: {} vs {}",
            middle(&opaque),
            middle(&translucent)
        );
    }
}
