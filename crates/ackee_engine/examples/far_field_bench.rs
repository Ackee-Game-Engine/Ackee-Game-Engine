//! Frame times for the terrain sample's 4 × 4 km far field (Phase 77), for `docs/perf.md`.
//!
//! Builds the scene's partition beside it (cells, index and HLOD, as `ackee world build` and
//! the World panel do), waits for what is around the start to load, then flies the camera 40 m
//! up from near one corner towards the other at `--speed` metres a second of the wall clock
//! (60 by default, a fast car) for `--distance` metres, drawn headless with the temporal filter, waiting for the GPU after every frame.
//! The streaming grid loads and adds cells on the I/O workers as the camera goes (preloads in
//! the background, as a wall-clock game has them) and draws everything beyond its layers'
//! ranges as HLOD. Prints the frame times in milliseconds and frames a second -- mean, median,
//! 95th and 99th percentiles, worst -- and what the grid did.
//!
//! ```text
//! cargo run --release -p ackee_engine --example far_field_bench -- [--whole] [--no-hlod]
//!     [--width 1920] [--height 1080] [--speed 60] [--distance 3400] [--downlevel] [--rebuild]
//! ```
//!
//! The grid's clock is let run (the camera flies by the frame, not by the game's clock), and a
//! partition already written beside the scene is used unless `--rebuild` is given.
//! `--whole` spawns the world whole with no grid (every cell's content at once, what HLOD and
//! streaming save); `--no-hlod` streams without HLOD (nothing drawn past the ranges).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::Simulation;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::render::{AntiAliasing, PostSettings, Tier};
use ackee_engine::scene::Name;
use ackee_engine::world_grid::WorldGrid;

struct Options {
    whole: bool,
    hlod: bool,
    width: u32,
    height: u32,
    speed: f32,
    distance: f32,
    downlevel: bool,
    rebuild: bool,
}

fn options() -> Options {
    let mut options = Options {
        whole: false,
        hlod: true,
        width: 1920,
        height: 1080,
        speed: 60.0,
        distance: 3400.0,
        downlevel: false,
        rebuild: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> f64 {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--whole" => options.whole = true,
            "--no-hlod" => options.hlod = false,
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--speed" => options.speed = number() as f32,
            "--distance" => options.distance = number() as f32,
            "--downlevel" => options.downlevel = true,
            "--rebuild" => options.rebuild = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

fn main() {
    let options = options();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/terrain_assets")
        .canonicalize()
        .expect("the terrain sample's assets");
    let built = Instant::now();
    // A partition already written for this scene is used as it is (a run checks its hash).
    let written = root.join("far_field.cells/index.ron");
    let index = match (
        options.rebuild,
        ackee_engine::scene::far_field::CellIndex::load(&written),
    ) {
        (false, Ok(index)) => index,
        _ => ackee_engine::far_field_build::write_partition(&root, "far_field.ron")
            .expect("the partition builds")
            .expect("the far field has a partition"),
    };
    println!(
        "partition: {} cells, {} with HLOD ({} proxy triangles, {} impostor instances), built in {:.1} s",
        index.cells.len(),
        index.cells.iter().filter(|c| c.hlod.is_some()).count(),
        index
            .cells
            .iter()
            .map(|c| u64::from(c.hlod_triangles))
            .sum::<u64>(),
        index
            .cells
            .iter()
            .map(|c| u64::from(c.hlod_impostors))
            .sum::<u64>(),
        built.elapsed().as_secs_f64()
    );
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    if options.downlevel {
        renderer
            .set_tier(Tier::Downlevel)
            .expect("every GPU has the Downlevel tier");
    }
    renderer.set_post_settings(PostSettings {
        anti_aliasing: AntiAliasing::Taa,
        ..Default::default()
    });
    let mut app = App::new();
    ackee_engine::render::insert_renderer(app.world_mut(), renderer);
    app.world_mut()
        .insert_resource(ackee_engine::preload::BackgroundPreloads);
    if options.whole {
        app.world_mut()
            .insert_resource(ackee_engine::world_grid::SpawnWhole);
    }
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: root.clone(),
            scene: root.join("far_field.ron"),
            save_dir: std::env::temp_dir(),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let loaded = Instant::now();
    let mut sim = app.into_simulation().expect("the far field starts");
    println!(
        "scene started in {:.1} s{}",
        loaded.elapsed().as_secs_f64(),
        if options.whole { " (whole)" } else { "" }
    );
    if let Some(grid) = sim.world_mut().resource_mut::<WorldGrid>() {
        if !options.hlod {
            grid.settings.hlod = None;
        }
        // The camera flies by the frame, not by the game's clock, so the clock is let run:
        // a held frame would draw the same view again and flatter the times.
        grid.settings.hold_clock = false;
    }
    let camera = sim
        .world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == "Camera")
        .map(|(e, _)| e)
        .expect("the camera");
    let place = |sim: &mut Simulation, along: f32| {
        let t = 150.0 + along / std::f32::consts::SQRT_2;
        let at = Vec3::new(t, 40.0, t);
        let ahead = at + Vec3::new(300.0, -40.0, 300.0);
        let transform = Transform::from_xyz(at.x, at.y, at.z).looking_at(ahead, Vec3::Y);
        sim.world_mut().insert(camera, transform).unwrap();
    };
    let frame = |sim: &mut Simulation| {
        let start = Instant::now();
        sim.step().expect("a frame");
        let renderer = sim.world().resource::<Renderer>().expect("the renderer");
        renderer
            .device()
            .poll(ackee_engine::render::wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        start.elapsed()
    };
    // The loading screen: frames at the start until what is around it is in (30 s at most).
    let loading = Instant::now();
    let mut waited = 0;
    place(&mut sim, 0.0);
    while loading.elapsed() < Duration::from_secs(30) {
        frame(&mut sim);
        waited += 1;
        let busy = sim
            .world()
            .resource::<WorldGrid>()
            .is_some_and(WorldGrid::loading);
        if waited > 30 && !busy {
            break;
        }
    }
    println!(
        "loaded in {:.1} s ({waited} frames)",
        loading.elapsed().as_secs_f64()
    );
    // The flight, by the wall clock, as a game moves: the grid has the time a real one has.
    let mut times: Vec<Duration> = Vec::new();
    let flight = Instant::now();
    loop {
        let along = options.speed * flight.elapsed().as_secs_f32();
        if along > options.distance {
            break;
        }
        place(&mut sim, along);
        times.push(frame(&mut sim));
    }
    let world = sim.world();
    let renderer = world.resource::<Renderer>().unwrap();
    let info = renderer.info();
    let stats = renderer.stats();
    times.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let fps = |d: Duration| 1.0 / d.as_secs_f64();
    println!(
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier
    );
    println!(
        "{}x{}, {} timed frames, {} entities in the world at the end",
        options.width,
        options.height,
        times.len(),
        world.entity_count()
    );
    if let Some(grid) = world.resource::<WorldGrid>() {
        println!("grid: {:?}", grid.stats);
    }
    println!(
        "drawn at the end: {} impostor instances",
        stats.impostor_instances
    );
    println!(
        "frame: mean {:.2} ms ({:.0} fps), median {:.2} ms ({:.0} fps), 95th {:.2} ms ({:.0} fps), \
         99th {:.2} ms ({:.0} fps), worst {:.2} ms",
        ms(mean),
        fps(mean),
        ms(percentile(0.5)),
        fps(percentile(0.5)),
        ms(percentile(0.95)),
        fps(percentile(0.95)),
        ms(percentile(0.99)),
        fps(percentile(0.99)),
        ms(*times.last().unwrap()),
    );
}
