//! Frame times over the island sample's terrain, for `docs/perf.md`.
//!
//! Loads `samples/terrain_assets/level.ron` headless, flies a camera over the island — tiles
//! streaming in, grass and palms growing around it — and renders every frame at the given size,
//! waiting for the GPU after each one, then prints the frame times.
//!
//! ```text
//! cargo run --release -p ackee_engine --example island_frame_times -- [--width 1920]
//!     [--height 1080] [--frames 600] [--speed 30] [--no-foliage] [--downlevel]
//! ```
//!
//! `--downlevel` renders on the WebGL2-level tier (four splat layers, CPU foliage culling) and
//! `--no-foliage` leaves the grass and palms out, to see what they cost. `WGPU_BACKEND` picks
//! the backend (`vulkan`, `dx12`, `gl`).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::game::load_scene_file;
use ackee_engine::prelude::*;
use ackee_engine::render::{
    AmbientOcclusion, AntiAliasing, Camera, PostSettings, Renderer, Tier, wgpu,
};
use ackee_engine::terrain::Terrain;
use ackee_engine::terrain_foliage::update_terrain_foliage;
use ackee_engine::terrain_streaming::stream_terrain;

struct Options {
    width: u32,
    height: u32,
    frames: usize,
    speed: f32,
    foliage: bool,
    downlevel: bool,
}

fn options() -> Options {
    let mut options = Options {
        width: 1920,
        height: 1080,
        frames: 600,
        speed: 30.0,
        foliage: true,
        downlevel: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> f64 {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number() as usize,
            "--speed" => options.speed = number() as f32,
            "--no-foliage" => options.foliage = false,
            "--downlevel" => options.downlevel = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// The island's assets, beside this crate.
fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/terrain_assets")
}

/// Where the camera is after flying `distance` meters: south to north across the island, then
/// back along a line to the east, at `height` meters above the ground it passes over.
fn camera_at(distance: f32) -> (Vec3, Vec3) {
    const LEG: f32 = 1700.0;
    let leg = (distance / LEG) as i32 % 2;
    let along = distance % LEG;
    let (x, forward) = if leg == 0 {
        (-250.0, Vec3::new(0.0, 0.0, -1.0))
    } else {
        (250.0, Vec3::new(0.0, 0.0, 1.0))
    };
    let z = if leg == 0 { 850.0 - along } else { -850.0 + along };
    (Vec3::new(x, 0.0, z), forward)
}

fn main() {
    let options = options();
    let renderer = match pollster::block_on(Renderer::headless(options.width, options.height)) {
        Ok(renderer) => renderer,
        Err(error) => panic!("no GPU adapter: {error}"),
    };
    let mut world = World::new();
    world.insert_resource(renderer);
    if options.downlevel {
        world
            .resource_mut::<Renderer>()
            .unwrap()
            .set_tier(Tier::Downlevel)
            .expect("every GPU has the Downlevel tier");
    }
    world
        .resource_mut::<Renderer>()
        .unwrap()
        .set_post_settings(PostSettings {
            anti_aliasing: AntiAliasing::Taa,
            ambient_occlusion: Some(AmbientOcclusion::default()),
            ..Default::default()
        });

    let level = assets().join("level.ron");
    load_scene_file(&mut world, &level).unwrap_or_else(|e| panic!("{}: {e}", level.display()));
    let camera = world
        .query_ref::<(Entity, &Camera)>()
        .map(|(entity, _)| entity)
        .next()
        .expect("the island's camera");

    // The island's own load radius and budget, as the level sets them.
    let (load_radius, tile_budget) = world
        .query_ref::<(Entity, &Terrain)>()
        .map(|(_, terrain)| (terrain.load_radius, terrain.tile_budget))
        .next()
        .expect("the island");

    let mut flown = 0.0f32;
    let mut frame = |world: &mut World, options: &Options| -> Duration {
        let (position, forward) = camera_at(flown);
        flown += options.speed / 60.0;
        let ground = ackee_engine::script_host::terrain_sample(world, position.x, position.z)
            .map_or(12.0, |sample| sample.height);
        let eye = Vec3::new(position.x, ground + 25.0, position.z);
        let look = eye + forward * 60.0 - Vec3::new(0.0, 12.0, 0.0);
        let transform = Transform {
            translation: eye,
            ..Transform::default()
        }
        .looking_at(look, Vec3::Y);
        let _ = world.insert(camera, transform);

        stream_terrain(world);
        if options.foliage {
            update_terrain_foliage(world);
        }
        let mut renderer = world.remove_resource::<Renderer>().expect("the renderer");
        let start = Instant::now();
        renderer.render_world(world).expect("frame renders");
        renderer
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        let elapsed = start.elapsed();
        world.insert_resource(renderer);
        elapsed
    };

    // Fly in: tiles and foliage stream around the camera before the measured frames.
    for _ in 0..240 {
        frame(&mut world, &options);
    }
    let mut times: Vec<Duration> = (0..options.frames)
        .map(|_| frame(&mut world, &options))
        .collect();

    let renderer = world.resource::<Renderer>().expect("the renderer");
    let info = renderer.info();
    let stats = renderer.stats();
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    println!(
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier
    );
    println!(
        "{}x{}, {} m load radius, {tile_budget} tile budget, foliage {}",
        options.width,
        options.height,
        load_radius,
        if options.foliage { "on" } else { "off" }
    );
    println!(
        "last frame: {} terrain nodes ({} in shadows), {} foliage instances ({} in shadows) \
         of {} candidates",
        stats.terrain_nodes,
        stats.terrain_shadow_nodes,
        stats.foliage_instances,
        stats.foliage_shadow_instances,
        stats.foliage_candidates,
    );
    println!(
        "{} frames: mean {:.2} ms ({:.0} fps), median {:.2} ms, 99th percentile {:.2} ms, \
         worst {:.2} ms",
        times.len(),
        ms(mean),
        1000.0 / ms(mean),
        ms(percentile(0.5)),
        ms(percentile(0.99)),
        ms(*times.last().unwrap()),
    );
}
