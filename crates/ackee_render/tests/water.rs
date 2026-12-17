//! Water surfaces (Phase 52c): the GPU lifts the surface by the same waves the CPU evaluates,
//! and a lake, a choppy ocean and a river draw on both tiers; a scene without water draws as
//! it did. The FFT ocean (Phase 52b) holds its spectrum, tiles without seams and draws the same
//! every run. Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::water::{
    RIPPLE_CELL, RIPPLE_CELLS, RippleMover, WaterMovers, WaterSurface, check_shader, gpu_heights,
};
use ackee_render::{
    Camera, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PostSettings, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;
use ackee_water::spectrum::{FFT_SIZE, Spectrum, dominant_wavelength, variance};
use ackee_water::{WaterBody, WaveSettings};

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

fn body(text: &str) -> WaterBody {
    WaterBody::parse(text).unwrap()
}

#[test]
fn the_gpu_surface_is_the_cpu_surface() {
    let _guard = gpu_lock();
    let Some(renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let ocean = body("(shape: Ocean, waves: Some((wind_speed: 13.0, choppiness: 0.8, seed: 9)))");
    let mut surface = WaterSurface::new(ocean, 2.0);
    surface.time = 3_600.0 + 37.25;
    let points: Vec<[f32; 2]> = (0..64)
        .map(|i| [(i % 8) as f32 * 13.7 - 50.0, (i / 8) as f32 * 9.3 - 30.0])
        .collect();
    let gpu = gpu_heights(
        renderer.device(),
        renderer.queue(),
        &check_shader().unwrap(),
        &surface,
        &points,
    );
    let mut worst = 0.0f32;
    for (p, g) in points.iter().zip(&gpu) {
        let cpu = surface.waves.height_at(p[0], p[1], surface.time);
        worst = worst.max((cpu - g).abs());
    }
    let hs = surface.waves.significant_height();
    assert!(
        worst < 0.02 * hs.max(1.0),
        "the GPU surface is {worst} m from the CPU's (Hs {hs} m)"
    );
}

/// A grey floor a few metres under the water, a camera looking down over it at an angle, and
/// a sun.
fn pond(renderer: &mut Renderer) -> World {
    let floor = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.55, 0.45, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 6.0, 12.0).looking_at(Vec3::new(0.0, 0.0, -10.0), Vec3::Y),
        Camera {
            near: 0.1,
            far: 2000.0,
            clear_color: [0.5, 0.65, 0.85, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.2, 0.22, 0.25],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(0.0, -3.0, 0.0),
        MeshRenderer {
            mesh: floor,
            material: grey,
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

fn mean_colour(image: &ImageData) -> [f32; 3] {
    let mut sum = [0.0f32; 3];
    for y in SIZE / 2..SIZE {
        for x in 0..SIZE {
            let p = image.pixel(x, y);
            for c in 0..3 {
                sum[c] += f32::from(p[c]);
            }
        }
    }
    sum.map(|s| s / (SIZE * SIZE / 2) as f32)
}

fn add(world: &mut World, text: &str) -> Entity {
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0),
        WaterSurface::new(body(text), 2.0),
    ))
}

#[test]
fn a_lake_an_ocean_and_a_river_draw_on_both_tiers() {
    let _guard = gpu_lock();
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-output/water");
    let _ = std::fs::create_dir_all(&out);
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = pond(&mut renderer);
        let dry = render(&mut renderer, &world);
        let cases = [
            (
                "calm_lake",
                "(shape: Lake(shore: [(-60.0, -80.0), (60.0, -80.0), (60.0, 30.0), (-60.0, 30.0)]), depth: 3.0, absorption: (0.6, 0.12, 0.08))",
            ),
            (
                "choppy_ocean",
                "(shape: Ocean, depth: 3.0, waves: Some((wind_speed: 12.0, choppiness: 0.9, seed: 2)), absorption: (0.5, 0.1, 0.07))",
            ),
            (
                "river",
                "(shape: River(points: [(-80.0, 0.0, -20.0), (0.0, 0.0, -10.0), (80.0, 0.0, -20.0)], width: 30.0), depth: 3.0)",
            ),
        ];
        for (name, text) in cases {
            let water = add(&mut world, text);
            let wet = render(&mut renderer, &world);
            let _ = wet.save_png(out.join(format!("{name}_{tier:?}.png")));
            let (d, w) = (mean_colour(&dry), mean_colour(&wet));
            // The water changes the lower half of the frame, and leans it blue against the
            // sandy floor.
            let change: f32 = (0..3).map(|c| (d[c] - w[c]).abs()).sum();
            assert!(
                change > 6.0,
                "{name} on {tier:?} changed the frame by {change}"
            );
            assert!(
                w[2] - w[0] > d[2] - d[0],
                "{name} on {tier:?} is not bluer than the floor: {w:?} vs {d:?}"
            );
            world.despawn(water);
        }
        // A scene without water draws as it did.
        let again = render(&mut renderer, &world);
        assert_eq!(again.rgba8, dry.rgba8, "{tier:?}");
    }
}

#[test]
fn crossing_the_surface_fogs_the_frame_exactly_when_the_camera_is_under_it() {
    let _guard = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            continue;
        };
        let mut world = pond(&mut renderer);
        add(
            &mut world,
            "(shape: Lake(shore: [(-100.0, -100.0), (100.0, -100.0), (100.0, 100.0), (-100.0, 100.0)]), depth: 3.0)",
        );
        let camera = world
            .query_ref::<(Entity, &Camera)>()
            .map(|(e, _)| e)
            .next()
            .unwrap();
        for y in [0.6f32, 0.3, 0.15, -0.15, -0.3, -0.6] {
            *world.get_mut::<Transform>(camera).unwrap() =
                Transform::from_xyz(0.0, y, 0.0).looking_to(Vec3::new(0.0, -0.05, -1.0), Vec3::Y);
            let image = render(&mut renderer, &world);
            let under = renderer.camera_underwater();
            assert_eq!(under, y < 0.0, "{tier:?} at {y}");
            // The sky at the top of the frame is there above the surface and fogged away under it.
            let top = image.pixel(SIZE / 2, 4);
            let sky = top[2] > 180 && top[0] > 100;
            assert_eq!(
                sky, !under,
                "{tier:?} at {y}: the top of the frame is {top:?}"
            );
        }
    }
}

#[test]
fn a_boat_leaves_a_wake_and_still_water_has_no_ripples() {
    let _guard = gpu_lock();
    if let Some(mut renderer) = headless_renderer(Tier::Downlevel) {
        let world = pond(&mut renderer);
        render(&mut renderer, &world);
        assert!(
            renderer.water_ripples().is_none(),
            "Downlevel has no ripples"
        );
    }
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = pond(&mut renderer);
    let lake = add(
        &mut world,
        "(shape: Lake(shore: [(-100.0, -100.0), (100.0, -100.0), (100.0, 100.0), (-100.0, 100.0)]), depth: 3.0)",
    );
    let frame = |world: &mut World, renderer: &mut Renderer, n: u32| {
        world.get_mut::<WaterSurface>(lake).unwrap().time = f64::from(n) / 60.0;
        render(renderer, world)
    };
    // Still water with nothing moving in it: the field never runs.
    for n in 0..30 {
        frame(&mut world, &mut renderer, n);
    }
    let still = renderer.water_ripples().unwrap();
    assert!(still.iter().all(|h| *h == 0.0), "no movers, no ripples");
    // A boat crossing in front of the camera along +X at 4 m/s for two seconds.
    for n in 30..150 {
        let x = -8.0 + (n - 30) as f32 * 4.0 / 60.0;
        world.insert_resource(WaterMovers(vec![RippleMover {
            position: Vec3::new(x, 0.0, -10.0),
            velocity: Vec3::new(4.0, 0.0, 0.0),
            radius: 1.2,
        }]));
        frame(&mut world, &mut renderer, n);
    }
    let field = renderer.water_ripples().unwrap();
    assert_eq!(field.len(), (RIPPLE_CELLS * RIPPLE_CELLS) as usize);
    // The camera is at (0, 6, 12): the field's corner is half its width behind it.
    let half = RIPPLE_CELLS as f32 * RIPPLE_CELL * 0.5;
    let corner = [
        (0.0f32 / RIPPLE_CELL).floor() * RIPPLE_CELL - half,
        (12.0f32 / RIPPLE_CELL).floor() * RIPPLE_CELL - half,
    ];
    let at = |x: f32, z: f32| {
        let i = ((x - corner[0]) / RIPPLE_CELL) as usize;
        let j = ((z - corner[1]) / RIPPLE_CELL) as usize;
        field[j * RIPPLE_CELLS as usize + i]
    };
    // Behind the boat, along where it went, the water still moves: the wake.
    let wake = (-16..0)
        .map(|k| at(k as f32 * 0.5, -10.0).abs())
        .fold(0.0f32, f32::max);
    assert!(wake > 1e-3, "the boat left a wake: {wake}");
    // Thirty metres off, where no ripple could have run in two seconds, the water is still.
    assert_eq!(at(25.0, 30.0), 0.0, "the ripples stay near the boat");
}

/// An ocean with waves at time `t` over the pond, on a Full renderer.
fn ocean_frame(renderer: &mut Renderer, settings: &str, t: f64) -> (World, ImageData) {
    let mut world = pond(renderer);
    let ocean = add(
        &mut world,
        &format!("(shape: Ocean, depth: 3.0, waves: Some({settings}))"),
    );
    world.get_mut::<WaterSurface>(ocean).unwrap().time = t;
    let image = render(renderer, &world);
    (world, image)
}

const STORM: &str = "(wind_speed: 12.0, choppiness: 0.8, seed: 3)";

fn storm_settings() -> WaveSettings {
    WaveSettings {
        wind_speed: 12.0,
        choppiness: 0.8,
        seed: 3,
        ..Default::default()
    }
}

#[test]
fn the_fft_oceans_tiles_hold_its_spectrum() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let t = 3_600.0 + 41.5;
    ocean_frame(&mut renderer, STORM, t);
    let tiles = renderer
        .water_fft()
        .expect("an ocean on Full wears the FFT ocean");
    let settings = storm_settings();
    let spectrum = Spectrum::for_waves(&settings);
    assert_eq!(tiles.len(), spectrum.cascades.len());
    for (c, (tile, cascade)) in tiles.iter().zip(&spectrum.cascades).enumerate() {
        assert_eq!(tile.size, cascade.size);
        // The GPU's transform is the CPU's reference, to the half float it is stored in.
        let cpu = cascade.heights(t);
        let gpu: Vec<f32> = tile.displacement.iter().map(|d| d[1]).collect();
        let largest = cpu.iter().fold(0.0f32, |m, h| m.max(h.abs()));
        let worst = cpu
            .iter()
            .zip(&gpu)
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(
            worst <= 0.01 * largest + 1e-5,
            "cascade {c}: the GPU is {worst} m from the CPU (largest {largest} m)"
        );
        // Its variance is the spectrum's over the tile's band ...
        let realised = variance(&gpu);
        let expected = cascade.expected_variance(&settings);
        assert!(
            (realised / expected - 1.0).abs() < 0.15,
            "cascade {c}: variance {realised} against the spectrum's {expected}"
        );
        // ... and its energy is at the band's longest waves, where the spectrum's tail is
        // highest.
        let found = dominant_wavelength(&gpu, tile.size);
        let longest = std::f32::consts::TAU / cascade.low;
        assert!(
            (found / longest - 1.0).abs() < 0.15,
            "cascade {c}: dominant wavelength {found} m, the band's longest {longest} m"
        );
    }
}

#[test]
fn the_fft_cascades_tile_without_seams() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    ocean_frame(&mut renderer, STORM, 12.25);
    let spectrum = Spectrum::for_waves(&storm_settings());
    for (c, cascade) in spectrum.cascades.iter().enumerate() {
        let size = cascade.size;
        // A line across two of the tile's edges, a quarter of a texel a step.
        let step = size / (4.0 * FFT_SIZE as f32);
        let points: Vec<[f32; 2]> = (0..(12 * FFT_SIZE))
            .map(|i| [size * 0.5 + i as f32 * step, 0.37 * size])
            .collect();
        let values: Vec<f32> = renderer
            .water_fft_probe(&points)
            .expect("the probe runs")
            .iter()
            .map(|v| v[c])
            .collect();
        let largest = values.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(largest > 0.0, "cascade {c} has waves");
        // The tile repeats: a tile over, in x and in z, is the same water.
        let shifted: Vec<[f32; 2]> = points
            .iter()
            .flat_map(|p| [[p[0] + size, p[1]], [p[0], p[1] - size]])
            .collect();
        let again = renderer.water_fft_probe(&shifted).unwrap();
        for (i, v) in values.iter().enumerate() {
            for other in [again[2 * i][c], again[2 * i + 1][c]] {
                assert!(
                    (v - other).abs() <= 1e-3 * largest,
                    "cascade {c}: {v} and {other} a tile apart"
                );
            }
        }
        // And it runs on over its edges as anywhere else: no step at x = size or 2·size is
        // bigger than the biggest step between its edges.
        let steps: Vec<(f32, f32)> = points
            .windows(2)
            .zip(values.windows(2))
            .map(|(p, v)| (p[0][0], (v[1] - v[0]).abs()))
            .collect();
        let at_edge = |x: f32| (x / size - (x / size).round()).abs() * size < 1.5 * step;
        let edge = steps
            .iter()
            .filter(|(x, _)| at_edge(*x))
            .fold(0.0f32, |m, (_, d)| m.max(*d));
        let inside = steps
            .iter()
            .filter(|(x, _)| !at_edge(*x))
            .fold(0.0f32, |m, (_, d)| m.max(*d));
        assert!(
            edge <= inside,
            "cascade {c}: a step of {edge} m at the tile's edge, at most {inside} m inside it"
        );
    }
}

#[test]
fn an_ocean_on_full_draws_the_same_every_run_and_only_an_ocean_wears_the_fft() {
    let _guard = gpu_lock();
    let Some(mut first) = headless_renderer(Tier::Full) else {
        return;
    };
    let (_, a) = ocean_frame(&mut first, STORM, 95.5);
    let a_tiles = first.water_fft().unwrap();
    // A frame at another time between, then the same time again.
    ocean_frame(&mut first, STORM, 20.0);
    let (_, b) = ocean_frame(&mut first, STORM, 95.5);
    assert_eq!(a.rgba8, b.rgba8, "the same frame twice on one renderer");
    let mut second = headless_renderer(Tier::Full).unwrap();
    let (_, c) = ocean_frame(&mut second, STORM, 95.5);
    assert_eq!(a.rgba8, c.rgba8, "the same frame on a second renderer");
    assert_eq!(
        second.water_fft().unwrap(),
        a_tiles,
        "the same tiles bit for bit"
    );

    // A lake on Full keeps its ripple bands, and the Downlevel tier never runs the FFT.
    let mut world = pond(&mut first);
    add(
        &mut world,
        "(shape: Lake(shore: [(-60.0, -80.0), (60.0, -80.0), (60.0, 30.0), (-60.0, 30.0)]), waves: Some((wind_speed: 5.0)))",
    );
    render(&mut first, &world);
    assert!(
        first.water_fft().is_none(),
        "a lake does not wear the FFT ocean"
    );
    if let Some(mut downlevel) = headless_renderer(Tier::Downlevel) {
        ocean_frame(&mut downlevel, STORM, 95.5);
        assert!(
            downlevel.water_fft().is_none(),
            "Downlevel draws the Gerstner surface alone"
        );
    }
}

/// The foam along a shore (`shore_foam`): 0.6 m of it unless the body says otherwise, none at 0,
/// and a narrower line a good deal thinner and broken up.
#[test]
fn a_body_says_how_wide_its_shore_foam_is() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let mut world = pond(&mut renderer);
    // A beach: the floor again, tilted up out of the water across the view.
    let beach = renderer.upload_mesh(&MeshData::plane(60.0, 1.0));
    let sand = renderer.create_material(MaterialDesc {
        base_color: [0.2, 0.16, 0.1, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((
        Transform {
            rotation: ackee_core::math::Quat::from_rotation_x(0.12),
            ..Transform::from_xyz(0.0, 0.0, 0.0)
        },
        MeshRenderer {
            mesh: beach,
            material: sand,
        },
    ));
    let mut draw = |shore_foam: &str| {
        let text =
            format!("(shape: Custom(min: (-30, -40), max: (30, 40)), depth: 3.0{shore_foam})");
        let water = world.spawn_bundle((Transform::default(), WaterSurface::new(body(&text), 1.0)));
        let image = render(&mut renderer, &world);
        world.despawn(water);
        image
    };
    let plain = draw("");
    assert!(
        plain.rgba8 == draw(", shore_foam: 0.6").rgba8,
        "0.6 m by default"
    );
    let none = draw(", shore_foam: 0.0");
    let foam = |image: &ImageData| -> Vec<u32> {
        image
            .rgba8
            .chunks(4)
            .zip(none.rgba8.chunks(4))
            .map(|(a, b)| u32::from(a[1].saturating_sub(b[1])))
            .collect()
    };
    let (wide, narrow) = (foam(&plain), foam(&draw(", shore_foam: 0.15")));
    let sum = |foam: &[u32]| foam.iter().sum::<u32>();
    let (wide, narrow) = (sum(&wide), sum(&narrow));
    eprintln!("foam: {wide} at 0.6 m, {narrow} at 0.15 m");
    assert!(wide > 2_000, "there is a shore with foam on it");
    assert!(narrow > 0 && narrow * 4 < wide, "a calm river's is thin");
}
