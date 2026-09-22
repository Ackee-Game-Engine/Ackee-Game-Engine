//! The procedural sky: the GPU's tables against the CPU model they were transliterated from.
//!
//! The two are the same integral with the same constants, so they should agree; what separates
//! them is the resolution of the tables the GPU reads and the ones the CPU computes directly,
//! which is worth about a percent. Skips (passes with a message) when no GPU adapter is
//! available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::atmosphere::Atmosphere;
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::atmosphere::AtmosphereSettings;
use ackee_render::{
    Camera, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PostSettings, RenderError,
    Renderer,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 64;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            // No tonemapping and no bloom, so a pixel is the linear radiance the sky put there.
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

fn sun_at(elevation_degrees: f32) -> Vec3 {
    let radians = elevation_degrees.to_radians();
    Vec3::new(0.0, radians.sin(), -radians.cos())
}

/// A camera pointing at `view`, under a sun at `elevation`, with nothing in the scene: every
/// pixel is sky.
fn sky_world(view: Vec3, elevation: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0).looking_to(view, pick_up(view)),
        Camera {
            // A narrow lens, so the middle of the frame really is the direction asked for
            // rather than an average over twenty degrees of sky.
            fov_y_radians: 4f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(-sun_at(elevation), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world
}

fn pick_up(view: Vec3) -> Vec3 {
    match view.y.abs() > 0.99 {
        true => Vec3::Z,
        false => Vec3::Y,
    }
}

/// The sky reddens the sun, and the sun reddens what it lands on.
///
/// This is the half that was missing until the measurements for `docs/perf.md` were taken: the
/// sky had been the real sky since 19j and the light falling out of it stayed white, so a sun
/// four degrees up lit a red sky and a neutral floor. Every photograph taken at that hour says
/// otherwise -- the air that reddens the sky is the air the sunlight came through.
#[test]
fn a_low_sun_lands_redder_than_a_high_one() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [1.0; 4],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let lit = |renderer: &mut Renderer, elevation: f32, sky: bool| {
        renderer.set_atmosphere(sky.then(AtmosphereSettings::default));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 4.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(-sun_at(elevation), Vec3::Y),
            DirectionalLight {
                color: [1.0; 3],
                intensity: 1.0,
                ambient: [0.0; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: floor,
                material: white,
            },
        ));
        centre(&render(renderer, &world))
    };
    // Red over blue: how warm the light on the floor is, whatever its brightness.
    let warmth = |c: [f32; 3]| f64::from(c[0]) / f64::from(c[2]).max(1e-6);

    let noon = warmth(lit(&mut renderer, 90.0, true));
    let dusk = warmth(lit(&mut renderer, 3.0, true));
    assert!(
        dusk > noon * 1.5,
        "a three-degree sun should land far warmer than an overhead one: {noon} -> {dusk}",
    );

    // And without an atmosphere nothing reddens anything: a scene lit by a cooked sky says
    // what colour its sun is and keeps it, at any elevation.
    let plain_noon = warmth(lit(&mut renderer, 90.0, false));
    let plain_dusk = warmth(lit(&mut renderer, 3.0, false));
    assert!(
        (plain_dusk - plain_noon).abs() < 0.05,
        "no atmosphere, no reddening: {plain_noon} -> {plain_dusk}",
    );
}

/// The linear radiance at the middle of the frame.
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

#[test]
fn the_sky_the_gpu_draws_is_the_sky_the_model_says() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let air = Atmosphere::default();
    renderer.set_atmosphere(Some(AtmosphereSettings {
        air,
        ..Default::default()
    }));
    // Near the zenith and near the horizon, with the sun at three heights. Both directions
    // are turned out of the plane the sun moves in, and the one overhead is tilted eleven
    // degrees off vertical, so the sun's own disc is never the pixel being measured.
    for elevation in [0.0f32, 30.0, 90.0] {
        for (name, view) in [
            ("the zenith", Vec3::new(0.2, 1.0, 0.0).normalize()),
            ("the horizon", Vec3::new(1.0, 0.02, 0.0).normalize()),
        ] {
            let world = sky_world(view, elevation);
            let frame = centre(&render(&mut renderer, &world));
            let expected = air.radiance(0.0, view, sun_at(elevation));
            let expected = [expected.x, expected.y, expected.z];
            for channel in 0..3 {
                let (got, want) = (frame[channel], expected[channel]);
                // A frame is eight bits a channel, so a value near zero cannot be compared by
                // ratio: half a level is the floor either way.
                let tolerance = (want * 0.02).max(2.0 / 255.0);
                assert!(
                    (got - want).abs() <= tolerance,
                    "{name} with the sun at {elevation} degrees, channel {channel}: \
                     the model says {want} and the frame says {got}"
                );
            }
        }
    }
}

#[test]
fn the_sun_is_a_disc_and_it_reddens_as_it_sets() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    // The sun's disc is about seventy microsteradians across, so its radiance is fourteen
    // thousand times a sun's worth of irradiance and it would pin an eight-bit frame at white
    // whatever colour it was. Stop down until it fits, the way a camera pointed at the sun has
    // to: only then is there a colour to measure.
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(5e-5),
        ..Default::default()
    });
    // Straight at the sun, high up: a bright disc.
    let world = sky_world(sun_at(60.0), 60.0);
    let high = centre(&render(&mut renderer, &world));
    assert!(high.iter().all(|&c| c > 0.1), "the sun is bright: {high:?}");

    // And at the horizon, where its light has come through the whole depth of the air.
    let world = sky_world(sun_at(0.5), 0.5);
    let low = centre(&render(&mut renderer, &world));
    let redness = |c: [f32; 3]| (c[0] + 1e-4) / (c[2] + 1e-4);
    assert!(
        redness(low) > redness(high) * 1.5,
        "and it reddens as it sets: {high:?} -> {low:?}"
    );

    // Look a few degrees off it and the disc is gone, so the pixel is much dimmer than the
    // disc was: a sun with no edge would leave no such step.
    let mut world = sky_world(sun_at(60.0), 60.0);
    for transform in world.query::<&mut Transform>() {
        if transform.translation == Vec3::ZERO {
            *transform = Transform::default().looking_to(sun_at(50.0), Vec3::Y);
            break;
        }
    }
    let beside = centre(&render(&mut renderer, &world));
    assert!(
        beside[1] < high[1] * 0.1,
        "the sun has an edge: {high:?} -> {beside:?}"
    );
}

#[test]
fn the_sky_lights_the_ground_and_a_lower_sun_lights_it_less() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [1.0; 4],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });

    // The sky's own light cannot be isolated by turning the sun off -- the sky is the sun,
    // scattered, so a sun of no brightness leaves no sky either. It is isolated by taking the
    // frame away instead: the same scene with and without an atmosphere differs by exactly
    // what the sky added, because without one and without a cube map the ambient is nothing.
    //
    // With one caveat that is the whole reason this is fiddly: an atmosphere also *takes* --
    // it reddens and dims the sun on the way in. So the frame without a sky is given a sun
    // already attenuated by the same air, and what is left between the two really is the sky.
    let sun_colour = |elevation: f32, sky: bool| match sky {
        true => [0.2; 3],
        false => (Atmosphere::default().sun_transmittance(0.0, sun_at(elevation)) * 0.2).to_array(),
    };
    let lit = |renderer: &mut Renderer, elevation: f32, sky: bool| {
        renderer.set_atmosphere(sky.then(AtmosphereSettings::default));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 4.0, 0.001).looking_at(Vec3::ZERO, Vec3::NEG_Z),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(-sun_at(elevation), Vec3::Y),
            DirectionalLight {
                // Dim, so that the sun's own light leaves room in the frame for the sky's,
                // and pre-attenuated where there is no atmosphere to do it.
                color: sun_colour(elevation, sky),
                intensity: 1.0,
                ambient: [0.0; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: floor,
                material: white,
            },
        ));
        centre(&render(renderer, &world))
    };

    let total = |c: [f32; 3]| c[0] + c[1] + c[2];
    let from_the_sky = |renderer: &mut Renderer, elevation: f32| {
        total(lit(renderer, elevation, true)) - total(lit(renderer, elevation, false))
    };
    let noon = from_the_sky(&mut renderer, 90.0);
    let dusk = from_the_sky(&mut renderer, 5.0);
    assert!(
        noon > 0.01,
        "a sky with no cube map behind it still lights the ground: {noon}"
    );
    assert!(
        dusk > 0.0 && dusk < noon,
        "and the light goes as the sun does: {noon} -> {dusk}"
    );
}

#[test]
fn a_bake_under_the_procedural_sky_gets_the_light_the_renderer_does() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The baker has no GPU and no tables: it evaluates the model per ray. So the check is that
    // the irradiance it would gather on a patch of ground is the irradiance the renderer's own
    // tables put there -- the same sky, arrived at two ways.
    // A wall, not a floor: its normal is horizontal and the sun is behind it, so the sun's own
    // light never reaches it and what is on it is the sky's. A floor would work too, but the
    // sky's share of a sunlit floor is half a per cent of it and an eight-bit frame cannot
    // resolve half a per cent of anything.
    let air = Atmosphere::default();
    let sun = Vec3::new(-40f32.to_radians().cos(), 40f32.to_radians().sin(), 0.0);
    let normal = Vec3::X;
    let baked = air.sky_irradiance(0.0, sun, normal);

    // The renderer's answer, read off the frame: a white Lambertian floor under the sky and
    // nothing else. Ackee folds the 1/pi of a Lambertian surface into its shading, so a white
    // floor under irradiance E comes out at E / pi in the frame.
    renderer.set_atmosphere(Some(AtmosphereSettings {
        air,
        ..Default::default()
    }));
    let floor = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let white = renderer.create_material(MaterialDesc {
        base_color: [1.0; 4],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(6.0, 1.0, 0.0).looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(-sun, Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    // The plane's own normal is +Y, so a quarter turn about Z stands it up facing +X.
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 1.0, 0.0),
            rotation: ackee_core::math::Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh: floor,
            material: white,
        },
    ));
    let frame = centre(&render(&mut renderer, &world));

    let expected = [baked.x, baked.y, baked.z].map(|e| e / std::f32::consts::PI);
    for channel in 0..3 {
        let (got, want) = (frame[channel], expected[channel]);
        // Five per cent, as the milestone asks. The two differ by the resolution of the
        // renderer's tables and by the cone the ambient lookup stands in for a hemisphere
        // with, and an eight-bit frame puts a floor under the smallest difference either can
        // show.
        let tolerance = (want * 0.05).max(2.0 / 255.0);
        assert!(
            (got - want).abs() <= tolerance,
            "channel {channel}: the baker gathers {want} and the renderer puts {got} there"
        );
    }
}

#[test]
fn distance_turns_a_surface_the_colour_of_the_air_in_front_of_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // The aerial-perspective table is a 3D texture and the Downlevel tier has no sampled-texture
    // slot to spare for one, so there the air in front of a wall does nothing and this has
    // nothing to measure. Every other test in this file runs on both tiers.
    if renderer.caps().tier != ackee_render::Tier::Full {
        eprintln!("skipping: aerial perspective needs the Full tier");
        return;
    }
    // Two hundred metres up: from exactly sea level a horizontal ray meets the ground within
    // a few kilometres, and there is no twenty kilometres of air to look through.
    renderer.set_atmosphere(Some(AtmosphereSettings {
        altitude_km: 0.2,
        ..Default::default()
    }));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });

    // The same wall, lit the same way, at a hundred metres and at twenty kilometres. A
    // directional light does not fall off with distance and the wall fills the frame either
    // way, so anything that separates the two frames is the air between.
    let wall = |renderer: &mut Renderer, distance: f32| {
        // Big enough to fill the view at whatever distance it is put.
        let mesh = renderer.upload_mesh(&MeshData::plane(distance * 4.0, 1.0));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 0.0).looking_to(Vec3::NEG_Z, Vec3::Y),
            Camera {
                near: 0.5,
                far: distance * 4.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(0.3, -0.6, -1.0), Vec3::Y),
            DirectionalLight {
                color: [1.0; 3],
                intensity: 0.4,
                ambient: [0.0; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        // The plane faces +Y, so a quarter turn about X stands it up facing the camera.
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
        centre(&render(renderer, &world))
    };

    let near = wall(&mut renderer, 100.0);
    let far = wall(&mut renderer, 20_000.0);
    let total = |c: [f32; 3]| c[0] + c[1] + c[2];
    assert!(
        total(far) < total(near) * 0.95,
        "twenty kilometres of air dims a grey wall: {near:?} -> {far:?}"
    );
    // And what is left is bluer than what it started as. The shift is a few per cent rather
    // than the dramatic thing a photograph of a mountain shows, because the table keeps one
    // averaged transmittance for the three channels -- Hillaire's own layout -- so the
    // colour comes from the light scattered in and not from red surviving better than blue.
    // A dark distant surface, which is what a mountain is, goes much bluer than this wall.
    let blueness = |c: [f32; 3]| (c[2] + 1e-4) / (c[0] + 1e-4);
    assert!(
        blueness(far) > blueness(near) * 1.02,
        "and turns it blue: {near:?} -> {far:?}"
    );
}

/// The brightest and the dimmest pixel of the rows from `top` down, as the sum of the channels.
fn spread(image: &ImageData, top: u32) -> (u32, u32) {
    let mut range = (u32::MAX, 0);
    for y in top..SIZE {
        for x in 0..SIZE {
            let level = image.pixel(x, y)[..3].iter().map(|&c| u32::from(c)).sum();
            range = (range.0.min(level), range.1.max(level));
        }
    }
    range
}

/// A few metres of air in a closed room add nothing anyone can see, and above all no sunlight.
///
/// The aerial-perspective froxels used to be marched as though each were a pixel of the sky:
/// a ray that met the model's planet ended there and took the planet's sunlit ground with it.
/// That is right for the sky and wrong for the air in front of a surface, whose ray the scene
/// ends -- and the planet's ground knows nothing of the scene's shadows, so the light landed
/// on the floor of a room with a metre of roof over it. It landed in squares, too: a camera
/// at sea level stands on the planet, the distance to the ground under it was rounding, and
/// each froxel took the whole term or none of it as its own rounding fell.
#[test]
fn the_air_in_a_closed_room_brings_no_sunlight_in_with_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    if renderer.caps().tier != ackee_render::Tier::Full {
        eprintln!("skipping: aerial perspective needs the Full tier");
        return;
    }
    // A hazy day, which is what made the squares bright enough to report.
    renderer.set_atmosphere(Some(AtmosphereSettings {
        air: Atmosphere {
            mie_scattering: 4.0e-3,
            mie_anisotropy: 0.76,
            ..Default::default()
        },
        sun_angular_diameter: 0.6,
        ..Default::default()
    }));
    let cube = renderer.upload_mesh(&MeshData::cube(1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });

    let mut world = World::new();
    // Standing in the room and looking down at its floor, which fills the lower half of the
    // frame: every ray there points below the horizon, which is where the rounding was.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.7, 2.0).looking_at(Vec3::new(0.0, 0.0, -1.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.46, -0.67, -0.59), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 3.0,
            ambient: [0.0; 3],
            shadows: true,
            ..Default::default()
        },
    ));
    // A floor, a roof a metre thick and four walls, overlapping at every edge so that no
    // sunlight gets in by a crack.
    for (centre, size) in [
        (Vec3::new(0.0, -0.1, 0.0), Vec3::new(10.0, 0.2, 10.0)),
        (Vec3::new(0.0, 3.5, 0.0), Vec3::new(10.6, 1.0, 10.6)),
        (Vec3::new(5.15, 1.5, 0.0), Vec3::new(0.3, 3.0, 10.6)),
        (Vec3::new(-5.15, 1.5, 0.0), Vec3::new(0.3, 3.0, 10.6)),
        (Vec3::new(0.0, 1.5, 5.15), Vec3::new(10.6, 3.0, 0.3)),
        (Vec3::new(0.0, 1.5, -5.15), Vec3::new(10.6, 3.0, 0.3)),
    ] {
        world.spawn_bundle((
            Transform::from_translation(centre).with_scale(size),
            MeshRenderer {
                mesh: cube,
                material: grey,
            },
        ));
    }

    // The floor is one material under one ambient light and no sun, so it is one colour give
    // or take the reflection's falloff. The squares were nearly two hundred levels apart,
    // summed over the three channels.
    let (dimmest, brightest) = spread(&render(&mut renderer, &world), SIZE / 2);
    assert!(
        brightest - dimmest <= 24,
        "the floor of a closed room is evenly lit: its pixels run from {dimmest} to {brightest}"
    );
}

/// From sea level, the sky under the horizon is the ground, and all of it is.
///
/// The same rounding as above, seen directly: where the distance to the ground came out as
/// nothing the ray was given nothing, so the lower half of the sky-view table was striped
/// black row by row. A wet floor reflects that half and a ceiling is lit by it.
#[test]
fn the_sky_under_the_horizon_is_the_ground_and_not_stripes_of_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    renderer.set_atmosphere(Some(AtmosphereSettings::default()));
    // Forty-five degrees down with nothing in the scene: the top of the frame is still well
    // under the horizon, so every pixel is the sky's idea of the ground.
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.7, 0.0).looking_to(Vec3::new(0.0, -1.0, -1.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(-sun_at(42.0), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 3.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    let (dimmest, brightest) = spread(&render(&mut renderer, &world), 0);
    assert!(dimmest > 0, "there is ground under the horizon: {dimmest}");
    assert!(
        brightest - dimmest <= 24,
        "and it is lit the same all over: its pixels run from {dimmest} to {brightest}"
    );
}

#[test]
fn turning_the_sky_off_gives_back_the_frame_it_had() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let floor = renderer.upload_mesh(&MeshData::plane(50.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 3.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.2, -1.0, -0.3), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));

    let mut frames = Vec::new();
    for settings in [None, Some(AtmosphereSettings::default()), None] {
        renderer.set_atmosphere(settings);
        frames.push(render(&mut renderer, &world).rgba8);
    }
    assert_ne!(frames[0], frames[1], "a sky changes the frame");
    assert_eq!(
        frames[0], frames[2],
        "and taking it away gives back the frame byte for byte"
    );
}
