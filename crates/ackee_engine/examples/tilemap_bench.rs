//! Frame times for a 1,000 × 1,000 tilemap, for `docs/perf.md` (Phase 58a).
//!
//! Spawns a scene of its own with the engine's loader: a 2D camera and a tilemap of the
//! platformer's tile set (`samples/platformer_assets/tiles.tileset.ron`), then fills the map's
//! one layer with `--size` × `--size` seeded tiles and lets `update_2d` build its drawing.
//! Each frame pans the camera across the map, runs `update_2d` and renders headless, waiting
//! for the GPU after every frame, so a frame's time is the CPU's work (bringing the drawing up
//! to date, culling the chunks and expanding the visible tiles into sprites) and the GPU's
//! together. It prints the frame times in milliseconds and frames a second, what building the
//! drawing costs (whole, a dirty map compared chunk by chunk, one touched tile), the CPU's
//! scopes and, where the device writes timestamps inside encoders, each pass's GPU time.
//!
//! ```text
//! cargo run --release -p ackee_engine --example tilemap_bench -- [--size 1000]
//!     [--pixels-per-tile 16] [--width 1920] [--height 1080] [--frames 600] [--downlevel]
//!     [--mode still|paint|paint-touch|animated]
//! ```
//!
//! `--pixels-per-tile` sets the zoom: 16 is a screen of 16-pixel tiles (about 8,000 at 1080p,
//! ADR 0093's figure), 4 a zoomed-out view of about 130,000. `--mode` sets what changes while
//! the map is drawn: nothing (`still`, no tile animated); one tile near the screen's centre
//! painted every frame with the map marked `dirty` (`paint`) or the cell touched
//! (`paint-touch`, as scripts paint); or one cell in sixteen the platformer's animated coin,
//! turning 8 times a second on a 60 Hz clock (`animated`). `WGPU_BACKEND` picks the backend.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::core::profile;
use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::Tier;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::two_d::{Tilemap2d, TilemapDrawCache, update_2d};

/// What changes in the map while it is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// Nothing: the map stands still.
    Still,
    /// One tile near the screen's centre is painted every frame and the map marked `dirty`.
    Paint,
    /// The same, with only the painted cell touched ([`Tilemap2d::touch`]).
    PaintTouch,
    /// One cell in sixteen is the animated coin (8 frames a second), on a 60 Hz game clock.
    Animated,
}

struct Options {
    size: i32,
    pixels_per_tile: f32,
    width: u32,
    height: u32,
    frames: usize,
    downlevel: bool,
    mode: Mode,
}

fn options() -> Options {
    let mut options = Options {
        size: 1000,
        pixels_per_tile: 16.0,
        width: 1920,
        height: 1080,
        frames: 600,
        downlevel: false,
        mode: Mode::Still,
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
            "--mode" => {
                options.mode = match args.next().as_deref() {
                    Some("still") => Mode::Still,
                    Some("paint") => Mode::Paint,
                    Some("paint-touch") => Mode::PaintTouch,
                    Some("animated") => Mode::Animated,
                    other => {
                        panic!("--mode is still, paint, paint-touch or animated, not {other:?}")
                    }
                }
            }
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
                if options.mode == Mode::Animated && (seed >> 20).is_multiple_of(16) {
                    tile = COIN;
                }
                layer.set(x, y, tile);
            }
        }
        state.dirty = true;
    }
    if options.mode == Mode::Animated {
        world.insert_resource(Time::default());
    }
    let built = Instant::now();
    update_2d(&mut world);
    let first_build = built.elapsed();
    // The median of five `update_2d`s after `change`.
    let mut timed = |change: &dyn Fn(&mut World)| -> Duration {
        let mut times: Vec<Duration> = (0..5)
            .map(|_| {
                change(&mut world);
                let start = Instant::now();
                update_2d(&mut world);
                start.elapsed()
            })
            .collect();
        times.sort();
        times[2]
    };
    // The whole map's drawing built again, its cache gone.
    let whole = timed(&|world| {
        world.remove::<TilemapDrawCache>(map);
        world.get_mut::<Tilemap2d>(map).unwrap().dirty = true;
    });
    // Marked dirty with nothing changed: every chunk compared with what it was drawn from.
    let compared = timed(&|world| world.get_mut::<Tilemap2d>(map).unwrap().dirty = true);
    // One cell painted and touched.
    let touched = timed(&|world| {
        let state = world.get_mut::<Tilemap2d>(map).unwrap();
        let tile = state.map.layers[0].get(10, 10);
        state.map.layers[0].set(10, 10, if tile == 1 { 2 } else { 1 });
        state.touch(0, (10, 10), (10, 10));
    });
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
    let mode = options.mode;
    let tile_count = world.get::<Tilemap2d>(map).unwrap().set.count.max(1) as u64;
    let mut paint_seed: u64 = 0x0007_A1E5;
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
        if let Some(time) = world.resource_mut::<Time>() {
            time.update_with_delta(Duration::from_secs_f64(1.0 / 60.0));
        }
        if matches!(mode, Mode::Paint | Mode::PaintTouch) {
            // A cell near the screen's centre, a different one each frame, takes the next tile
            // of a seeded stream that is not the one it has.
            let state = world.get_mut::<Tilemap2d>(map).unwrap();
            let layer = &mut state.map.layers[0];
            let x = (half_w + travel) as i32 + (index % 7) as i32 - 3;
            let y =
                (half_h + travel * (span - half_h * 2.0) / span) as i32 + (index % 5) as i32 - 2;
            paint_seed = paint_seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let mut tile = ((paint_seed >> 33) % tile_count) as u16;
            while tile == COIN || tile == layer.get(x, y) {
                tile = ((u64::from(tile) + 1) % tile_count) as u16;
            }
            layer.set(x, y, tile);
            match mode {
                Mode::PaintTouch => state.touch(0, (x, y), (x, y)),
                _ => state.dirty = true,
            }
        }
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
        "{} ({}), {:?} tier, mode {:?}",
        info.adapter_name, info.backend, info.tier, options.mode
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
        "the map's drawing built in {:.1} ms; built again whole {:.1} ms, compared when dirty \
         {:.3} ms, one tile touched {:.3} ms (medians of five)",
        ms(first_build),
        ms(whole),
        ms(compared),
        ms(touched),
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
    // Each scope's mean over the frames it ran in, on the GPU's track or the CPU's.
    let means = |gpu: bool| {
        let mut scopes: Vec<(String, Duration, u32)> = Vec::new();
        for record in &frames {
            for scope in record
                .scopes
                .iter()
                .filter(|s| (s.thread == profile::GPU_THREAD) == gpu)
            {
                match scopes.iter_mut().find(|(name, ..)| *name == scope.name) {
                    Some((_, total, count)) => {
                        *total += scope.duration;
                        *count += 1;
                    }
                    None => scopes.push((scope.name.to_string(), scope.duration, 1)),
                }
            }
        }
        scopes.sort_by_key(|(_, total, count)| std::cmp::Reverse(*total / *count));
        scopes
    };
    println!("CPU scopes, mean over {} timed frames:", frames.len());
    for (name, total, count) in means(false).iter().take(8) {
        println!("  {:<34} {:.3} ms", name, ms(*total / *count));
    }
    let passes = means(true);
    if passes.is_empty() {
        println!("no GPU pass timings: this device cannot write timestamps inside encoders");
        return;
    }
    println!("GPU passes, mean over {} timed frames:", frames.len());
    for (name, total, count) in passes.iter().take(10) {
        println!("  {:<34} {:.3} ms", name, ms(*total / *count));
    }
}
