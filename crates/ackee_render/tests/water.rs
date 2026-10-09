//! Water surfaces (Phase 52c): the GPU lifts the surface by the same waves the CPU evaluates,
//! and a lake, a choppy ocean and a river draw on both tiers; a scene without water draws as
//! it did. Skips (passes with a message) when no GPU adapter is available, unless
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
use ackee_water::WaterBody;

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
            let _ = wet.save_png(&out.join(format!("{name}_{tier:?}.png")));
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
