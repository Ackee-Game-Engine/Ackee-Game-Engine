//! Frame times for a 1,000 × 1,000 tilemap, for `docs/perf.md` (Phase 58a).
//!
//! Spawns a scene of its own with the engine's loader: a 2D camera and a tilemap of the
//! platformer's tile set (`samples/platformer_assets/tiles.tileset.ron`), then fills the map's
//! one layer with `--size` × `--size` seeded tiles (none of them animated) and lets `update_2d`
//! build its drawing. Each frame pans
//! the camera across the map, runs `update_2d` and renders headless, waiting for the GPU after
//! every frame, so a frame's time is the CPU's work (culling the chunks and expanding the
//! visible tiles into sprites) and the GPU's together. It prints the frame times in
//! milliseconds and frames a second, what one rebuild of the whole map's drawing costs, and,
//! where the device writes timestamps inside encoders, what each pass cost on the GPU.
//!
//! ```text
//! cargo run --release -p ackee_engine --example tilemap_bench -- [--size 1000]
//!     [--pixels-per-tile 16] [--width 1920] [--height 1080] [--frames 600] [--downlevel]
//! ```
//!
//! `--pixels-per-tile` sets the zoom: 16 is a screen of 16-pixel tiles (about 8,000 at 1080p,
//! ADR 0093's figure), 4 a zoomed-out view of about 130,000. `WGPU_BACKEND` picks the backend.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::core::profile;
use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::Tier;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::two_d::{Tilemap2d, update_2d};

struct Options {
    size: i32,
    pixels_per_tile: f32,
    width: u32,
    height: u32,
    frames: usize,
    downlevel: bool,
}

fn options() -> Options {
    let mut options = Options {
        size: 1000,
        pixels_per_tile: 16.0,
        width: 1920,
        height: 1080,
        frames: 600,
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
            "--size" => options.size = number() as i32,
            "--pixels-per-tile" => options.pixels_per_tile = number() as f32,
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number() as usize,
            "--downlevel" => options.downlevel = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

/// The platformer's animated tile (the coin); every other tile in its set is still.
const COIN: u16 = 48;

fn main() {
    let options = options();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/platformer_assets")
        .canonicalize()
        .expect("the platformer's assets");
    let mut renderer = pollster::block_on(Renderer::headless(options.width, options.height))
        .expect("a GPU adapter");
    if options.downlevel {
        renderer
            .set_tier(Tier::Downlevel)
            .expect("every GPU has the Downlevel tier");
    }
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    world.insert_resource(GameAssets {
        root: root.clone(),
        scene: root.join("tilemap_bench.ron"),
        save_dir: std::env::temp_dir(),
    });
    // One tile a world unit, so the camera's height in units is the screen's height in tiles.
    let tiles_high = options.height as f32 / options.pixels_per_tile;
    let text = format!(
        r#"(entities: [
            (
                name: Some("Camera"),
                transform: (translation: (0.0, 0.0, 10.0)),
                camera_2d: Some((height: {tiles_high}, clear_color: (0.05, 0.04, 0.09, 1.0))),
            ),
            (
                name: Some("Map"),
                tilemap: Some((tileset: "tiles.tileset.ron", cell_size: (1.0, 1.0),
                    layers: [(name: "ground", layer: 0, collision: false, navigation: false,
                              chunks: [])])),
            ),
        ])"#
    );
    let file = SceneFile::parse(&text, &root.join("tilemap_bench.ron")).expect("the scene parses");
    spawn_scene(&mut world, &file, &root).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(&mut world);

    let map = world
        .query_ref::<(Entity, &Tilemap2d)>()
        .map(|(e, _)| e)
        .next()
        .expect("the tilemap");
    let camera = world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == "Camera")
        .map(|(e, _)| e)
        .expect("the camera");
    {
        let state = world.get_mut::<Tilemap2d>(map).unwrap();
        let count = state.set.count.max(1) as u64;
        let layer = &mut state.map.layers[0];
        // A seeded stream, so every run draws the same map.
        let mut seed: u64 = 0x2D_7113;
        for y in 0..options.size {
            for x in 0..options.size {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let mut tile = ((seed >> 33) % count) as u16;
                if tile == COIN {
                    tile = 0;
                }
                layer.set(x, y, tile);
            }
        }
        state.dirty = true;
    }
    let built = Instant::now();
    update_2d(&mut world);
    let first_build = built.elapsed();
    // What one rebuild of the whole map's drawing costs: what a painted tile or an animated
    // tile's turn pays today, since `update_2d` draws a changed map again whole.
    let mut rebuilds: Vec<Duration> = (0..5)
        .map(|_| {
            let state = world.get_mut::<Tilemap2d>(map).unwrap();
            state.dirty = true;
            let start = Instant::now();
            update_2d(&mut world);
            start.elapsed()
        })
        .collect();
    rebuilds.sort();
    let quads: usize = world
        .get::<ackee_engine::two_d::TilemapRender>(map)
        .unwrap()
        .layers
        .iter()
        .flat_map(|l| &l.chunks)
        .map(|c| c.quads.len())
        .sum();

    // The camera pans along the map's diagonal, a screen's width every hundred frames, from a
    // corner of the screen inside the map, so the visible chunks change as a game's do.
    let half_w = tiles_high * options.width as f32 / options.height as f32 * 0.5;
    let half_h = tiles_high * 0.5;
    let span = options.size as f32;
    let mut index = 0usize;
    let mut frame = |world: &mut World| -> Duration {
        let start = Instant::now();
        let travel = (index as f32 * half_w * 2.0 / 100.0) % (span - half_w * 2.0).max(1.0);
        index += 1;
        if let Some(t) = world.get_mut::<Transform>(camera) {
            // The map's rows run down from y = 0.
            t.translation.x = half_w + travel;
            t.translation.y = -(half_h + travel * (span - half_h * 2.0) / span);
        }
        ackee_engine::scene::hierarchy::propagate_transforms(world);
        update_2d(world);
        let mut renderer = world.remove_resource::<Renderer>().expect("the renderer");
        renderer.render_world(world).expect("frame renders");
        renderer
            .device()
            .poll(ackee_engine::render::wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes the frame");
        world.insert_resource(renderer);
        start.elapsed()
    };
    for _ in 0..60 {
        frame(&mut world);
    }
    profile::set_capacity(options.frames + 8);
    profile::set_enabled(true);
    let mut times: Vec<Duration> = Vec::with_capacity(options.frames);
    for i in 0..options.frames {
        profile::begin_frame(i as u64);
        times.push(frame(&mut world));
        profile::end_frame();
    }
    profile::set_enabled(false);
    let renderer = world.resource::<Renderer>().unwrap();
    let info = renderer.info();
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
        "{0} x {0} map, {quads} tiles, at {1}x{2}, {3} pixels a tile ({4:.0} x {5:.0} tiles on \
         screen)",
        options.size,
        options.width,
        options.height,
        options.pixels_per_tile,
        half_w * 2.0,
        half_h * 2.0,
    );
    println!(
        "the map's drawing built in {:.1} ms; rebuilt whole: median {:.1} ms, best {:.1} ms",
        ms(first_build),
        ms(rebuilds[rebuilds.len() / 2]),
        ms(rebuilds[0]),
    );
    println!(
        "frame: mean {:.2} ms ({:.0} fps), median {:.2} ms ({:.0} fps), 99th {:.2} ms ({:.0} fps), \
         best {:.2} ms",
        ms(mean),
        fps(mean),
        ms(percentile(0.5)),
        fps(percentile(0.5)),
        ms(percentile(0.99)),
        fps(percentile(0.99)),
        ms(times[0]),
    );
    let frames = profile::frames();
    let mut passes: Vec<(String, Duration, u32)> = Vec::new();
    for record in &frames {
        for scope in record
            .scopes
            .iter()
            .filter(|s| s.thread == profile::GPU_THREAD)
        {
            match passes.iter_mut().find(|(name, ..)| *name == scope.name) {
                Some((_, total, count)) => {
                    *total += scope.duration;
                    *count += 1;
                }
                None => passes.push((scope.name.to_string(), scope.duration, 1)),
            }
        }
    }
    if passes.is_empty() {
        println!("no GPU pass timings: this device cannot write timestamps inside encoders");
        return;
    }
    passes.sort_by_key(|(_, total, count)| std::cmp::Reverse(*total / *count));
    println!("GPU passes, mean over {} timed frames:", frames.len());
    for (name, total, count) in passes.iter().take(10) {
        println!("  {:<34} {:.3} ms", name, ms(*total / *count));
    }
}
