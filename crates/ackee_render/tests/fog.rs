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

/// A renderer of any size, set up like [`headless_renderer`]'s.
fn sized_renderer(width: u32, height: u32, tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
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

/// The linear light at a pixel, all three channels added.
fn light_at(image: &ImageData, x: u32, y: u32) -> f32 {
    let pixel = image.pixel(x, y);
    (0..3)
        .map(|i| {
            let c = f32::from(pixel[i]) / 255.0;
            match c <= 0.04045 {
                true => c / 12.92,
                false => ((c + 0.055) / 1.055).powf(2.4),
            }
        })
        .sum()
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(name))
            .unwrap();
    }
}

/// Uniform white fog and nothing else: no sun, no ambient, a black sky. What is left in the
/// frame is the light the fog scatters from the lamps.
fn lamp_fog() -> FogSettings {
    FogSettings {
        density: 0.02,
        falloff: 0.0,
        albedo: [1.0; 3],
        anisotropy: 0.0,
        ..Default::default()
    }
}

fn dark_world(camera_far: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            near: 0.1,
            far: camera_far,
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
    world
}

/// Where a column's profile is half its peak above and below the peak, between pixels, and the
/// peak.
fn half_max_edges(values: &[f32]) -> (f32, f32, f32) {
    let (peak_row, peak) =
        values.iter().enumerate().fold(
            (0, 0.0f32),
            |best, (i, &v)| if v > best.1 { (i, v) } else { best },
        );
    let half = peak * 0.5;
    let mut top = peak_row;
    while top > 0 && values[top - 1] >= half {
        top -= 1;
    }
    let mut bottom = peak_row;
    while bottom + 1 < values.len() && values[bottom + 1] >= half {
        bottom += 1;
    }
    let cross = |inside: usize, outside: usize| {
        let (a, b) = (values[inside], values[outside]);
        inside as f32 + (outside as f32 - inside as f32) * (a - half) / (a - b).max(1e-6)
    };
    let upper = if top > 0 { cross(top, top - 1) } else { 0.0 };
    let lower = if bottom + 1 < values.len() {
        cross(bottom, bottom + 1)
    } else {
        values.len() as f32
    };
    (upper, lower, peak)
}

/// A lighthouse's beam, seen from the side: a 4.5-degree cone forty metres out, pointing across
/// the view. The camera's far plane -- and so the light clusters' -- is at twenty metres, so the
/// whole shaft is past the grid the froxels read their lamps from; the froxels used to light
/// such a shaft only in the blocks of whichever clusters the last slice's lists happened to
/// hold, and drew its edge as a staircase of froxels wherever they did. Drawn per pixel, the
/// shaft has to be a cone: one unbroken band that widens in step with the distance from the
/// lamp, with edges that are straight lines.
#[test]
fn a_narrow_spot_lights_a_clean_cone_past_the_cluster_grid() {
    let _guard = gpu_lock();
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 360;
    let apex = Vec3::new(-14.0, 0.0, -40.0);
    let beam = |world: &mut World| {
        world.spawn_bundle((
            Transform::from_translation(apex).looking_to(Vec3::X, Vec3::Y),
            SpotLight {
                color: [1.0; 3],
                intensity: 2.0e7,
                range: 70.0,
                inner_angle: 1.6f32.to_radians(),
                outer_angle: 4.5f32.to_radians(),
                ..Default::default()
            },
        ));
    };
    // The Downlevel tier has no froxels and draws no shaft (a lamp lights no cone there): it
    // has only to draw the frame.
    if let Some(mut renderer) = sized_renderer(WIDTH, HEIGHT, Tier::Downlevel) {
        let mut world = dark_world(20.0);
        beam(&mut world);
        renderer.set_fog(lamp_fog());
        render(&mut renderer, &world);
    }
    let Some(mut renderer) = sized_renderer(WIDTH, HEIGHT, Tier::Full) else {
        return;
    };
    let mut world = dark_world(20.0);
    beam(&mut world);
    renderer.set_fog(lamp_fog());
    for _ in 0..8 {
        render(&mut renderer, &world);
    }
    let image = render(&mut renderer, &world);
    save(&image, "fog_beam_side.png");

    // Where a point at the beam's depth lands across the frame: sixty degrees down, so
    // tan(30) * 40 metres either side of the middle row, and 16:9 of that across.
    let half_height = 40.0 * 30f32.to_radians().tan();
    let pixels_per_metre = HEIGHT as f32 / (2.0 * half_height);
    let column =
        |along: f32| (WIDTH as f32 * 0.5 + (apex.x + along) * pixels_per_metre).round() as u32;
    let profile = |x: u32| -> Vec<f32> { (0..HEIGHT).map(|y| light_at(&image, x, y)).collect() };

    // Conical: the width at half the peak grows in step with the distance from the lamp.
    let mut ratios = Vec::new();
    let mut last_width = 0.0;
    for along in [8.0f32, 12.0, 16.0, 20.0, 25.0, 30.0, 35.0, 40.0] {
        let values = profile(column(along));
        let (upper, lower, peak) = half_max_edges(&values);
        assert!(
            peak > 0.02 && peak < 2.9,
            "{along} m along: a peak of {peak} is either nothing or clipped"
        );
        let width = (lower - upper) / pixels_per_metre;
        assert!(
            width > last_width,
            "{along} m along: the shaft is {width} m wide and was {last_width} m nearer the lamp"
        );
        last_width = width;
        ratios.push(width / along);
        // One band, not a row of blocks: nothing lit away from it.
        let middle = (upper + lower) * 0.5;
        let reach = ((lower - upper) * 1.5).max(6.0);
        for (row, &v) in values.iter().enumerate() {
            if (row as f32 - middle).abs() > reach {
                assert!(
                    v < peak * 0.05,
                    "{along} m along: row {row} is lit ({v} of a peak of {peak}) well outside \
                     the cone"
                );
            }
        }
    }
    let mean = ratios.iter().sum::<f32>() / ratios.len() as f32;
    for (i, ratio) in ratios.iter().enumerate() {
        assert!(
            (ratio - mean).abs() < mean * 0.2,
            "the shaft's width over its distance from the lamp should hold steady, and is \
             {ratios:?} (sample {i})"
        );
    }

    // Unbroken and straight-edged: along the whole shaft, column by column, the peak changes
    // smoothly and the upper edge stays on one straight line -- where the froxels drew it in
    // steps four pixels wide at this size.
    let (first, last) = (column(10.0), column(40.0));
    let mut edges = Vec::new();
    let mut previous_peak = None;
    for x in first..=last {
        let (upper, _, peak) = half_max_edges(&profile(x));
        if let Some(previous) = previous_peak {
            assert!(
                peak > previous * 0.8 && peak < previous * 1.25,
                "column {x}: the shaft's brightness jumps from {previous} to {peak}"
            );
        }
        previous_peak = Some(peak);
        edges.push((x as f32, upper));
    }
    let n = edges.len() as f32;
    let (sx, sy) = edges
        .iter()
        .fold((0.0, 0.0), |(sx, sy), &(x, y)| (sx + x, sy + y));
    let (mx, my) = (sx / n, sy / n);
    let slope = edges.iter().map(|&(x, y)| (x - mx) * (y - my)).sum::<f32>()
        / edges.iter().map(|&(x, _)| (x - mx) * (x - mx)).sum::<f32>();
    let worst = edges
        .iter()
        .map(|&(x, y)| (y - (my + slope * (x - mx))).abs())
        .fold(0.0f32, f32::max);
    assert!(
        worst < 0.75,
        "the shaft's upper edge strays {worst} pixels from a straight line"
    );
}

/// The light a lamp scatters into the fog round `centre` on the screen, as a sum over a box
/// `half` pixels either side.
fn glow(image: &ImageData, centre: (u32, u32), half: u32) -> f32 {
    let mut total = 0.0;
    for y in centre.1 - half..=centre.1 + half {
        for x in centre.0 - half..=centre.0 + half {
            total += light_at(image, x, y);
        }
    }
    total
}

/// A lamp that moves through fog takes its light with it. The camera stays where it is -- the
/// case where each froxel's history is read in place -- the lamp settles at one place, and then
/// jumps twelve metres to another. Two frames later nothing of it is left where it was.
/// Without the neighbourhood clamp the froxels kept nine tenths of the old light a frame:
/// eighty-one per cent of it two frames on, and still forty-three per cent eight frames on.
///
/// Where it went, the glow comes up faster than it did, though not at once: the rim of a glow
/// is next to froxels with nothing in them, so this frame's neighbourhood there cannot tell new
/// light from jitter and the history is blended as ever. Without the clamp it had nineteen per
/// cent of the new light two frames on and fifty-seven eight frames on; the clamp lifts the
/// rest of the glow from the first frame.
///
/// Both kinds of lamp: a point light, which the froxels draw, and a spot light, which is drawn
/// per pixel and keeps no history at all, so all of it moves in the one frame.
#[test]
fn a_lamp_that_moves_through_fog_leaves_no_trail() {
    let _guard = gpu_lock();
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 180;
    let Some(mut renderer) = sized_renderer(WIDTH, HEIGHT, Tier::Full) else {
        return;
    };
    renderer.set_fog(lamp_fog());
    // A black wall behind everything, so every pixel has a surface to carry the fog.
    let wall = renderer.upload_mesh(&MeshData::plane(200.0, 1.0));
    let black = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    // Twelve metres apart, fifteen out: far enough that neither lamp reaches the other's box.
    let (here, there) = (Vec3::new(-6.0, 0.0, -15.0), Vec3::new(6.0, 0.0, -15.0));
    let half_height = 15.0 * 30f32.to_radians().tan();
    let pixels_per_metre = HEIGHT as f32 / (2.0 * half_height);
    let on_screen = |p: Vec3| {
        (
            (WIDTH as f32 * 0.5 + p.x * pixels_per_metre).round() as u32,
            HEIGHT / 2,
        )
    };
    let half = (1.5 * pixels_per_metre) as u32;
    for spot in [false, true] {
        let mut world = dark_world(100.0);
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(0.0, 0.0, -40.0),
                rotation: ackee_core::math::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                ..Default::default()
            },
            MeshRenderer {
                mesh: wall,
                material: black,
            },
        ));
        // Pointing up, so a spot light's cone is a column through its own box.
        let lift = if spot { Vec3::Y * 2.0 } else { Vec3::ZERO };
        let placed = |at: Vec3| Transform::from_translation(at - lift).looking_to(Vec3::Y, Vec3::Z);
        let lamp = match spot {
            false => world.spawn_bundle((
                placed(here),
                ackee_render::PointLight {
                    color: [1.0; 3],
                    intensity: 40000.0,
                    range: 5.0,
                    ..Default::default()
                },
            )),
            true => world.spawn_bundle((
                placed(here),
                SpotLight {
                    color: [1.0; 3],
                    intensity: 400000.0,
                    range: 5.0,
                    inner_angle: 10f32.to_radians(),
                    outer_angle: 20f32.to_radians(),
                    ..Default::default()
                },
            )),
        };
        for _ in 0..30 {
            render(&mut renderer, &world);
        }
        let settled = render(&mut renderer, &world);
        let before = glow(&settled, on_screen(here), half);
        let empty = glow(&settled, on_screen(there), half);
        assert!(
            before > empty * 10.0 + 1.0,
            "spot {spot}: the lamp lights its own box ({before}) and not the other ({empty})"
        );
        if let Some(t) = world.get_mut::<Transform>(lamp) {
            t.translation = there - lift;
        }
        let lit = before - empty;
        // What is left where it was, and what has come up where it went, some frames after it
        // moved.
        let mut moved = settled;
        let mut after = |frames: usize, least_arrived: f32| {
            for _ in 0..frames {
                moved = render(&mut renderer, &world);
            }
            let left = glow(&moved, on_screen(here), half) - empty;
            let arrived = glow(&moved, on_screen(there), half) - empty;
            assert!(
                left <= lit * 0.02,
                "spot {spot}: after the lamp left, {left} of its {lit} is still where it was"
            );
            let least = if spot { 0.98 } else { least_arrived };
            assert!(
                arrived >= lit * least,
                "spot {spot}: after the lamp arrived, only {arrived} of its {lit} is there"
            );
            moved.clone()
        };
        after(2, 0.4);
        let moved = after(6, 0.85);
        save(
            &moved,
            &format!(
                "fog_moved_lamp_{}.png",
                ["point", "spot"][usize::from(spot)]
            ),
        );
    }
}

/// The same frames twice, from two renderers, are the same bytes: the resolve's clamp and the
/// beams' sample offsets are functions of the frame and nothing else. A spot light sweeping
/// through fog beside a point light, with the camera still for the first half (the history
/// read in place) and then turning (the history reprojected).
#[test]
fn fog_with_a_sweeping_beam_repeats_byte_for_byte() {
    let _guard = gpu_lock();
    let run = || -> Option<Vec<Vec<u8>>> {
        let mut renderer = sized_renderer(160, 90, Tier::Full)?;
        renderer.set_fog(lamp_fog());
        let mut world = World::new();
        let camera = world.spawn_bundle((
            Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
            Camera {
                near: 0.1,
                far: 100.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        let lamp = world.spawn_bundle((
            Transform::from_xyz(0.0, 2.0, -20.0),
            SpotLight {
                color: [1.0; 3],
                intensity: 1.0e6,
                range: 60.0,
                inner_angle: 2f32.to_radians(),
                outer_angle: 5f32.to_radians(),
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.5, -12.0),
            ackee_render::PointLight {
                color: [1.0, 0.8, 0.6],
                intensity: 300.0,
                range: 6.0,
                ..Default::default()
            },
        ));
        let mut frames = Vec::new();
        for frame in 0..16 {
            if let Some(t) = world.get_mut::<Transform>(lamp) {
                t.rotation = ackee_core::math::Quat::from_rotation_y(
                    frame as f32 * 0.05 - std::f32::consts::FRAC_PI_2,
                );
            }
            if frame >= 8
                && let Some(t) = world.get_mut::<Transform>(camera)
            {
                t.rotation = ackee_core::math::Quat::from_rotation_y((frame - 7) as f32 * 0.01);
            }
            frames.push(render(&mut renderer, &world).rgba8);
        }
        Some(frames)
    };
    let Some(first) = run() else {
        return;
    };
    let second = run().unwrap();
    for (i, (a, b)) in first.iter().zip(&second).enumerate() {
        assert!(
            a == b,
            "frame {i} differs between two runs of the same frames"
        );
    }
    assert_ne!(first[0], first[15], "and the beam did sweep");
}

/// A street lamp pointing down: a 20-degree cone, eight metres long, bright enough in the lamp
/// fog to read without clipping.
fn street_lamp(world: &mut World, at: Vec3, intensity: f32) -> ackee_ecs::Entity {
    world.spawn_bundle((
        Transform::from_translation(at).looking_to(Vec3::NEG_Y, Vec3::Z),
        SpotLight {
            color: [1.0; 3],
            intensity,
            range: 8.0,
            inner_angle: 10f32.to_radians(),
            outer_angle: 20f32.to_radians(),
            ..Default::default()
        },
    ))
}

/// Twelve lamps in a row across the view, each pointing down into the fog: every one draws its
/// shaft, per pixel, and they are all the same shaft. Until ADR 0061 the nearest eight were
/// drawn per pixel and the other four went through the froxels, as rows of squares.
#[test]
fn every_spot_light_in_the_fog_draws_its_shaft() {
    let _guard = gpu_lock();
    const WIDTH: u32 = 640;
    const HEIGHT: u32 = 360;
    let Some(mut renderer) = sized_renderer(WIDTH, HEIGHT, Tier::Full) else {
        return;
    };
    renderer.set_fog(lamp_fog());
    let mut world = dark_world(100.0);
    let lamps: Vec<Vec3> = (0..12)
        .map(|i| Vec3::new(-22.0 + i as f32 * 4.0, 3.0, -30.0))
        .collect();
    for &at in &lamps {
        street_lamp(&mut world, at, 400000.0);
    }
    for _ in 0..8 {
        render(&mut renderer, &world);
    }
    let image = render(&mut renderer, &world);
    save(&image, "fog_twelve_lamps.png");
    assert_eq!(renderer.fog_beams(), 12, "every lamp is a beam");
    assert!(renderer.fog_beams_per_tile() >= 12);

    // Three metres under each lamp, and halfway between two at a metre under them, where no
    // cone reaches.
    let half_height = 30.0 * 30f32.to_radians().tan();
    let pixels_per_metre = HEIGHT as f32 / (2.0 * half_height);
    let on_screen = |p: Vec3| {
        (
            (WIDTH as f32 * 0.5 + p.x * pixels_per_metre).round() as u32,
            (HEIGHT as f32 * 0.5 - p.y * pixels_per_metre).round() as u32,
        )
    };
    let half = pixels_per_metre as u32;
    let shafts: Vec<f32> = lamps
        .iter()
        .map(|&at| glow(&image, on_screen(at - Vec3::Y * 3.0), half))
        .collect();
    let mut sorted = shafts.clone();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let between = glow(
        &image,
        on_screen(lamps[5] + Vec3::new(2.0, -1.0, 0.0)),
        half / 2,
    );
    assert!(
        median > between * 20.0 + 1.0,
        "the shafts ({median}) stand out of the dark ({between})"
    );
    for (i, shaft) in shafts.iter().enumerate() {
        assert!(
            *shaft > median * 0.75 && *shaft < median * 1.33,
            "lamp {i} draws {shaft} where the others draw {median}: {shafts:?}"
        );
    }
}

/// Three lamps in one place, and a tile that can list only one of them: it lists the brightest,
/// and the frame is that lamp's shaft alone. A desktop GPU never fills a list -- a tile holds
/// all 4,096 beams a frame can have -- so the cap is the test's.
#[test]
fn a_full_tile_keeps_the_brightest_beam() {
    let _guard = gpu_lock();
    let run = |intensities: &[f32], cap: Option<usize>| -> Option<ImageData> {
        let mut renderer = sized_renderer(320, 180, Tier::Full)?;
        renderer.set_fog(lamp_fog());
        renderer.cap_fog_beams_per_tile(cap);
        let mut world = dark_world(100.0);
        for &intensity in intensities {
            street_lamp(&mut world, Vec3::new(0.0, 3.0, -15.0), intensity);
        }
        for _ in 0..6 {
            render(&mut renderer, &world);
        }
        let image = render(&mut renderer, &world);
        if cap.is_some() {
            assert_eq!(renderer.fog_beams_per_tile(), 1);
        }
        Some(image)
    };
    let Some(capped) = run(&[40000.0, 360000.0, 120000.0], Some(1)) else {
        return;
    };
    let alone = run(&[360000.0], None).unwrap();
    let all = run(&[40000.0, 360000.0, 120000.0], None).unwrap();
    save(&capped, "fog_full_tile.png");
    let worst = capped
        .rgba8
        .iter()
        .zip(&alone.rgba8)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    assert!(
        worst <= 1,
        "a full tile draws the brightest lamp alone, off by {worst}"
    );
    let total = |image: &ImageData| image.rgba8.iter().map(|&c| u64::from(c)).sum::<u64>();
    assert!(
        total(&all) > total(&alone),
        "and without the cap all three are drawn"
    );
}

/// A hundred lamps sweeping through the fog, the camera still and then turning: the binning
/// and the shafts are the same bytes from one run to the next.
#[test]
fn a_hundred_beams_repeat_byte_for_byte() {
    let _guard = gpu_lock();
    let run = || -> Option<Vec<Vec<u8>>> {
        let mut renderer = sized_renderer(160, 90, Tier::Full)?;
        renderer.set_fog(lamp_fog());
        let mut world = dark_world(100.0);
        let camera = world
            .query::<(ackee_ecs::Entity, &Camera)>()
            .map(|(entity, _)| entity)
            .next()
            .unwrap();
        let lamps: Vec<ackee_ecs::Entity> = (0..100)
            .map(|i| {
                let at = Vec3::new(
                    (i % 10) as f32 * 3.0 - 13.5,
                    3.0,
                    -8.0 - (i / 10) as f32 * 3.0,
                );
                street_lamp(&mut world, at, 200000.0)
            })
            .collect();
        let mut frames = Vec::new();
        for frame in 0..10 {
            for (i, &lamp) in lamps.iter().enumerate() {
                if let Some(t) = world.get_mut::<Transform>(lamp) {
                    t.rotation =
                        ackee_core::math::Quat::from_rotation_z(
                            (frame as f32 * 0.07 + i as f32 * 0.3).sin() * 0.4,
                        ) * ackee_core::math::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                }
            }
            if frame >= 5
                && let Some(t) = world.get_mut::<Transform>(camera)
            {
                t.rotation = ackee_core::math::Quat::from_rotation_y((frame - 4) as f32 * 0.02);
            }
            frames.push(render(&mut renderer, &world).rgba8);
        }
        assert!(renderer.fog_beams() > 90, "{} beams", renderer.fog_beams());
        Some(frames)
    };
    let Some(first) = run() else {
        return;
    };
    let second = run().unwrap();
    for (i, (a, b)) in first.iter().zip(&second).enumerate() {
        assert!(
            a == b,
            "frame {i} differs between two runs of the same frames"
        );
    }
    assert_ne!(first[0], first[9], "and the lamps did swing");
}

/// The highlight a lamp leaves on a wet road under toon shading is its bulb's: a bigger bulb
/// leaves a wider one, as it does under the physical shading.
///
/// It used to be the painted highlight the toon look gives the sun -- a disc about fifteen
/// degrees across in reflection, the same whatever lit it. Under a street lamp a few metres up
/// that is a lit disc on the road a metre wide, brighter than the lamp's pool round it, and it
/// is what Fogbound showed under every lamp on a wet night: a bright round blob where the cone
/// meets the road, the same size for every lamp. The fog has nothing to do with it; the wet
/// road does. The highlight here is measured as what a smooth road adds over a matte one.
#[test]
fn a_lamp_leaves_its_bulbs_highlight_on_a_toon_road() {
    let _guard = gpu_lock();
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 180;
    let Some(mut renderer) = sized_renderer(WIDTH, HEIGHT, Tier::Full) else {
        return;
    };
    renderer.set_toon(Some(ackee_render::ToonSettings::default()));
    let floor = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    let road = |renderer: &mut Renderer, roughness: f32| {
        renderer.create_material(MaterialDesc {
            base_color: [0.05, 0.05, 0.05, 1.0],
            roughness,
            metallic: 0.0,
            ..Default::default()
        })
    };
    let (wet, matte) = (road(&mut renderer, 0.3), road(&mut renderer, 1.0));
    // The column of the frame through the lamp's reflection, as the road's light rises over a
    // matte road's.
    let mut highlight = |radius: f32| -> Vec<f32> {
        let mut shot = |material| {
            let mut world = dark_world(100.0);
            for (transform, _) in world.query::<(&mut Transform, &Camera)>() {
                *transform = Transform::from_xyz(0.0, 1.8, 0.0)
                    .looking_at(Vec3::new(0.0, 0.0, -4.0), Vec3::Y);
            }
            world.spawn_bundle((
                Transform::default(),
                MeshRenderer {
                    mesh: floor,
                    material,
                },
            ));
            world.spawn_bundle((
                Transform::from_xyz(0.0, 4.6, -8.0),
                ackee_render::PointLight {
                    color: [1.0; 3],
                    intensity: 60000.0,
                    range: 15.0,
                    radius,
                    ..Default::default()
                },
            ));
            for _ in 0..4 {
                render(&mut renderer, &world);
            }
            render(&mut renderer, &world)
        };
        let (smooth, rough) = (shot(wet), shot(matte));
        save(&smooth, &format!("toon_lamp_highlight_{radius}.png"));
        (0..HEIGHT)
            .map(|y| (light_at(&smooth, WIDTH / 2, y) - light_at(&rough, WIDTH / 2, y)).max(0.0))
            .collect()
    };
    let width = |profile: &[f32]| {
        let (upper, lower, peak) = half_max_edges(profile);
        assert!(peak > 0.01, "a wet road shows a highlight at all ({peak})");
        lower - upper
    };
    let small = width(&highlight(0.05));
    let large = width(&highlight(0.6));
    eprintln!("the highlights are {small} and {large} pixels tall");
    // The painted disc was 74 pixels tall under the small bulb and 89 under the large one: two
    // fifths of the frame, and all but the same for both.
    assert!(
        small < HEIGHT as f32 / 4.0,
        "a five-centimetre bulb leaves a highlight {small} pixels tall, a quarter of the frame"
    );
    assert!(
        large > small * 1.4,
        "a bulb twelve times as wide leaves a highlight {large} pixels tall where the small one \
         leaves {small}: it is the bulb's, not a painted disc the size of the sun's"
    );
}

/// A spot light's `volumetric` scales its shaft and nothing else: at a half the shaft is half as
/// bright, at zero there is none (and no beam), and the floor it lights is lit the same.
#[test]
fn a_spot_lights_fog_intensity_scales_its_shaft_and_not_its_light() {
    let _guard = gpu_lock();
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 180;
    let Some(mut renderer) = sized_renderer(WIDTH, HEIGHT, Tier::Full) else {
        return;
    };
    renderer.set_fog(lamp_fog());
    let floor = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let mut shot = |volumetric: f32| {
        let mut world = dark_world(100.0);
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(0.0, -3.0, -15.0),
                ..Default::default()
            },
            MeshRenderer {
                mesh: floor,
                material: grey,
            },
        ));
        world.spawn_bundle((
            Transform::from_xyz(0.0, 3.0, -15.0).looking_to(Vec3::NEG_Y, Vec3::Z),
            SpotLight {
                color: [1.0; 3],
                intensity: 200000.0,
                range: 10.0,
                inner_angle: 10f32.to_radians(),
                outer_angle: 20f32.to_radians(),
                volumetric,
                ..Default::default()
            },
        ));
        for _ in 0..6 {
            render(&mut renderer, &world);
        }
        let image = render(&mut renderer, &world);
        (image, renderer.fog_beams())
    };
    let (full, beams) = shot(1.0);
    let (half, _) = shot(0.5);
    let (none, no_beams) = shot(0.0);
    assert_eq!((beams, no_beams), (1, 0));
    // In the air a metre under the lamp, and on the floor where the cone lands (seen through the
    // shaft, so what the shaft adds is taken out with the image that has none).
    let half_height = 15.0 * 30f32.to_radians().tan();
    let row = |y: f32| (HEIGHT as f32 * 0.5 - y * HEIGHT as f32 / (2.0 * half_height)) as u32;
    let air = |image: &ImageData| glow(image, (WIDTH / 2, row(2.0)), 2);
    let (a_full, a_half, a_none) = (air(&full), air(&half), air(&none));
    assert!(
        a_none < a_full * 0.02,
        "no shaft at zero: {a_none} of {a_full}"
    );
    let ratio = (a_half - a_none) / (a_full - a_none);
    assert!(
        (ratio - 0.5).abs() < 0.03,
        "half the shaft at a half: {ratio}"
    );
    let ground = |image: &ImageData| light_at(image, WIDTH / 2, row(-2.95) + 1);
    assert!(
        ground(&none) > 0.05,
        "the floor under the lamp is lit without a shaft ({})",
        ground(&none)
    );
}

/// A fog volume that moves takes its thicker air with it, frame by frame: the Veilwood's fog
/// banks drift along their paths by their transforms, and nothing about them is baked.
///
/// A wall behind a 12 m box of thick air on the left of the view; the box is then moved to the
/// right, a step a frame, and within a few frames the right is the dim side. The Full tier's
/// froxels only: the Downlevel tier draws height fog in closed form and has no volumes.
#[test]
fn a_moving_fog_volume_takes_its_air_with_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let distance = 40.0;
    let mut world = wall_world(&mut renderer, distance);
    renderer.set_fog(FogSettings {
        density: 0.002,
        falloff: 0.0,
        albedo: [0.0; 3],
        ..Default::default()
    });
    let bank = world.spawn_bundle((
        Transform::from_xyz(-10.0, 0.0, -20.0),
        FogVolume {
            shape: VolumeShapeDesc::Box {
                size: [12.0, 40.0, 20.0],
            },
            blend: 1.0,
            fog: FogSettings {
                density: 0.08,
                falloff: 0.0,
                albedo: [0.0; 3],
                ..Default::default()
            },
        },
    ));
    // The light on the wall a quarter of the way in from each side of the frame.
    let sides = |image: &ImageData| {
        let side = |x: u32| {
            (SIZE / 2 - 4..SIZE / 2 + 4)
                .map(|y| f32::from(image.pixel(x, y)[0]))
                .sum::<f32>()
        };
        (side(SIZE / 4), side(SIZE * 3 / 4))
    };
    let mut image = render(&mut renderer, &world);
    for _ in 0..24 {
        image = render(&mut renderer, &world);
    }
    let (left, right) = sides(&image);
    assert!(
        left < right * 0.8,
        "the bank on the left dims the left: {left} against {right}"
    );
    // Across to the right, two metres a frame.
    for step in 1..=10 {
        world.get_mut::<Transform>(bank).unwrap().translation.x = -10.0 + 2.0 * step as f32;
        image = render(&mut renderer, &world);
    }
    for _ in 0..3 {
        image = render(&mut renderer, &world);
    }
    let (left, right) = sides(&image);
    assert!(
        right < left * 0.8,
        "the bank went right and took its air with it: {left} against {right}"
    );
}
