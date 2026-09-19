//! Volumetric fog: what it takes out of a frame, and what it puts back in.
//!
//! The froxel volume is the Full tier's; the Downlevel tier integrates exponential height fog
//! in closed form instead. Both are checked against the same arithmetic, because both are
//! meant to be the same fog -- what Downlevel loses is the shadows in it, not the amount of
//! it. Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::fog::FogSettings;
use ackee_render::{
    Camera, DirectionalLight, Exposure, FogVolume, MaterialDesc, MeshRenderer, PostSettings,
    RenderError, Renderer, SpotLight, Tier,
};
use ackee_scene::Transform;
use ackee_scene::volume::VolumeShapeDesc;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 96;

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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The linear radiance at the middle of the frame. Linear, because transmittance multiplies
/// light and not the eighth-bit code a frame stores it as: comparing the bytes would have the
/// fog look half as thick as it is.
fn centre(image: &ImageData) -> [f32; 3] {
    let pixel = image.pixel(SIZE / 2, SIZE / 2);
    std::array::from_fn(|i| {
        let c = f32::from(pixel[i]) / 255.0;
        match c <= 0.04045 {
            true => c / 12.92,
            false => ((c + 0.055) / 1.055).powf(2.4),
        }
    })
}

/// A wall `distance` away, facing the camera, lit only by a dim sun behind the camera's
/// shoulder. Nothing else is in the frame, so the wall's brightness is what the fog changed.
fn wall_world(renderer: &mut Renderer, distance: f32) -> World {
    let mesh = renderer.upload_mesh(&MeshData::plane(distance * 4.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.8, 0.8, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            near: 0.1,
            far: distance * 4.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    // Straight down the view, so the fog's phase function is the same everywhere in the
    // frame and the check is about how much fog there is rather than which way it scatters.
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 0.5,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 0.0, -distance),
            rotation: ackee_core::math::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh,
            material: grey,
        },
    ));
    world
}

#[test]
fn uniform_fog_takes_out_what_the_arithmetic_says_on_both_tiers() {
    let _guard = gpu_lock();
    // Fog of a known density and no height falloff at all, so the integral along the view is
    // just density times distance and there is one number to check against.
    let density = 0.02f32;
    let distance = 40.0f32;
    let settings = FogSettings {
        density,
        // A falloff of zero makes the density the same at every height, which is the case the
        // closed form and the froxel march have to agree on before anything else.
        falloff: 0.0,
        // Black fog: it takes light out and puts none back, so the frame is transmittance
        // alone and the scattering term cannot hide an error in the extinction.
        albedo: [0.0; 3],
        ..Default::default()
    };
    let expected_transmittance = (-density * distance).exp();

    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = wall_world(&mut renderer, distance);
        renderer.set_fog(FogSettings::default());
        let clear = centre(&render(&mut renderer, &world));
        renderer.set_fog(settings);
        // The froxel volume is blended with its own history, so the first frame after a change
        // is part way there. A handful of frames settles it.
        for _ in 0..24 {
            render(&mut renderer, &world);
        }
        let fogged = centre(&render(&mut renderer, &world));
        for channel in 0..3 {
            let want = clear[channel] * expected_transmittance;
            // Five per cent. The froxel march takes the integral in sixty-four steps laid out
            // square in depth, and reads it with a filter between two of them, so it lands
            // near the closed form rather than on it.
            assert!(
                (fogged[channel] - want).abs() <= want * 0.05,
                "{tier:?} channel {channel}: {density} of fog over {distance} metres should \
                 leave {want} of {} and leaves {}",
                clear[channel],
                fogged[channel]
            );
        }
    }
}

#[test]
fn a_lit_froxel_is_brighter_than_a_shadowed_one() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // A lamp over a corridor of fog, with a slab across half of it. The fog under the slab is
    // in the lamp's shadow and scatters nothing; the fog beside it is lit. That difference is
    // what a shaft of light is, and this is the whole point of a froxel volume: an analytic
    // fog cannot tell the two halves apart.
    renderer.set_fog(FogSettings {
        density: 0.1,
        falloff: 0.0,
        albedo: [1.0; 3],
        anisotropy: 0.0,
        ..Default::default()
    });
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let dark = renderer.create_material(MaterialDesc {
        base_color: [0.02, 0.02, 0.02, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    // Looking down the corridor from above, so the frame is floor from edge to edge and every
    // pixel has a surface to carry the fog in front of it.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 9.0, 16.0).looking_at(Vec3::new(0.0, 0.0, -6.0), Vec3::Y),
        Camera {
            near: 0.1,
            far: 200.0,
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
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: dark,
        },
    ));
    // The lamp hangs over the middle of the corridor, pointing straight down.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 8.0, -6.0).looking_to(Vec3::NEG_Y, Vec3::Z),
        SpotLight {
            color: [1.0; 3],
            intensity: 30000.0,
            range: 60.0,
            inner_angle: 40f32.to_radians(),
            outer_angle: 60f32.to_radians(),
            shadows: true,
            ..Default::default()
        },
    ));
    // A slab under the lamp, over the left half: everything below it is in shadow, air
    // included.
    world.spawn_bundle((
        Transform::from_xyz(-5.0, 5.0, -6.0).with_scale(Vec3::new(10.0, 0.4, 24.0)),
        MeshRenderer {
            mesh: cube,
            material: dark,
        },
    ));

    // The fog's own in-scattered light, with nothing of the surfaces in it.
    renderer.set_debug_view(ackee_render::DebugView::Fog);
    for _ in 0..24 {
        render(&mut renderer, &world);
    }
    let image = render(&mut renderer, &world);
    let brightness = |from: u32, to: u32| {
        let mut total = 0.0;
        for y in (SIZE / 3)..(SIZE * 2 / 3) {
            for x in from..to {
                let p = image.pixel(x, y);
                total += f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2]);
            }
        }
        total
    };
    let shadowed = brightness(SIZE / 8, SIZE * 3 / 8);
    let lit = brightness(SIZE * 5 / 8, SIZE * 7 / 8);
    assert!(
        lit > shadowed * 1.5,
        "the fog the lamp reaches is brighter than the fog under the slab: {shadowed} vs {lit}"
    );
    assert!(lit > 0.0, "and the lit half is not simply black");
}

#[test]
fn a_fog_volume_thickens_the_air_only_where_it_is() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let distance = 40.0;
    let world_without = wall_world(&mut renderer, distance);
    renderer.set_fog(FogSettings {
        density: 0.005,
        falloff: 0.0,
        albedo: [0.0; 3],
        ..Default::default()
    });
    for _ in 0..24 {
        render(&mut renderer, &world_without);
    }
    let thin = centre(&render(&mut renderer, &world_without));

    // The same scene with a box of thicker air across the middle of the view.
    let mut world_with = wall_world(&mut renderer, distance);
    world_with.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, -20.0),
        FogVolume {
            shape: VolumeShapeDesc::Box {
                size: [40.0, 40.0, 20.0],
            },
            blend: 1.0,
            fog: FogSettings {
                density: 0.05,
                falloff: 0.0,
                albedo: [0.0; 3],
                ..Default::default()
            },
        },
    ));
    for _ in 0..24 {
        render(&mut renderer, &world_with);
    }
    let thick = centre(&render(&mut renderer, &world_with));
    assert!(
        thick[0] < thin[0] * 0.75,
        "a box of thicker air dims what is behind it: {thin:?} -> {thick:?}"
    );
}

#[test]
fn taking_the_fog_away_gives_back_the_frame_it_had() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let world = wall_world(&mut renderer, 20.0);
        let mut frames = Vec::new();
        for settings in [
            FogSettings::default(),
            FogSettings {
                density: 0.05,
                ..Default::default()
            },
            FogSettings::default(),
        ] {
            renderer.set_fog(settings);
            frames.push(render(&mut renderer, &world).rgba8);
        }
        assert_ne!(frames[0], frames[1], "{tier:?}: fog changes the frame");
        assert_eq!(
            frames[0], frames[2],
            "{tier:?}: and taking it away gives back the frame byte for byte"
        );
    }
}
