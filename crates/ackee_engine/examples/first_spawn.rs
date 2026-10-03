//! What a prefab's first spawn costs, with and without preloading it (Phase 32b), for
//! `docs/perf.md`.
//!
//! ```text
//! cargo run --release -p ackee_engine --example first_spawn -- \
//!     --root <asset dir> --scene <scene.ron> [--pack <game.ackpak>] [--preload] \
//!     [--frames N] [--size WxH] <prefab>...
//! ```
//!
//! A headless renderer draws the scene (a camera and a sun is enough) at a fixed step, each
//! frame timed with the GPU's work waited for. Without `--preload` the prefabs are spawned at
//! frame 120, cold: their models and textures are decoded and uploaded in that frame, which is
//! what a game without a prewarm pays the first time an enemy comes. With `--preload` they are
//! preloaded at frame 10 and run in the background ([`BackgroundPreloads`]), and spawned at
//! frame 120 or ten frames after the last one is ready, whichever is later. The frame the
//! spawn falls in is printed against the median frame around it, and so is the slowest frame
//! the preload ran through. `--pack` mounts a cooked pack at the asset directory, which is how a
//! packaged game reads everything; without it the loose files are read (and a virtual model's
//! clusters built at load, which a packaged game never does).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ackee_engine::game::labels::ENGINE_REQUESTS;
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::preload::BackgroundPreloads;
use ackee_engine::prelude::*;
use ackee_engine::scene::{AssetPreloads, EngineRequests, PrefabRequest, PreloadState};
use ackee_engine::schedule::{Stage, system};

const SPAWN_FRAME: u64 = 120;
const PRELOAD_FRAME: u64 = 10;
const WARM_FRAME: u64 = 5;

#[derive(Default)]
struct Log {
    spawn_frame: Option<u64>,
    ready_frame: Option<u64>,
    /// When this frame's engine requests began, and what they took, by frame.
    requests_began: Option<std::time::Instant>,
    requests: Vec<(u64, Duration)>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut root = None;
    let mut scene = None;
    let mut pack = None;
    let mut preload = false;
    let mut frames = 400u64;
    let (mut width, mut height) = (1280u32, 720u32);
    let mut prefabs: Vec<String> = Vec::new();
    let mut warm: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--scene" => scene = args.next().map(PathBuf::from),
            "--pack" => pack = args.next().map(PathBuf::from),
            "--preload" => preload = true,
            "--warm" => warm.extend(args.next()),
            "--frames" => frames = args.next().and_then(|n| n.parse().ok()).unwrap_or(frames),
            "--size" => {
                let size = args.next().unwrap_or_default();
                let (w, h) = size.split_once('x').expect("--size WxH");
                (width, height) = (w.parse().unwrap(), h.parse().unwrap());
            }
            other => prefabs.push(other.to_owned()),
        }
    }
    let (Some(root), Some(scene)) = (root, scene) else {
        eprintln!(
            "usage: first_spawn --root <dir> --scene <scene.ron> [--pack <file>] [--preload] <prefab>..."
        );
        std::process::exit(2);
    };
    if let Some(pack) = &pack {
        let opened = ackee_engine::vfs::Pack::open(pack).expect("the pack opens");
        ackee_engine::vfs::mount(&root, opened);
    }
    let log = Arc::new(Mutex::new(Log::default()));
    // The profiler's scopes for the spawn frame, printed below.
    ackee_engine::core::profile::set_enabled(true);
    ackee_engine::core::profile::set_capacity(1024);
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: root.clone(),
            scene: root.join(&scene),
            save_dir: std::env::temp_dir().join("ackee-first-spawn-saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.world_mut().insert_resource(BackgroundPreloads);
    let system_log = log.clone();
    let wanted = prefabs.clone();
    // In the pre-update, so the spawn is in this frame's engine requests.
    app.add_system_to(Stage::PreUpdate, move |world: &mut World| {
        let frame = world.resource::<Time>().map_or(0, Time::frame);
        let mut log = system_log.lock().unwrap();
        if preload && frame == PRELOAD_FRAME {
            if world.resource::<AssetPreloads>().is_none() {
                world.insert_resource(AssetPreloads::default());
            }
            let preloads = world.resource_mut::<AssetPreloads>().unwrap();
            for prefab in &wanted {
                preloads.request(prefab);
            }
        }
        if preload && frame > PRELOAD_FRAME && log.ready_frame.is_none() {
            let preloads = world.resource::<AssetPreloads>().unwrap();
            if wanted
                .iter()
                .all(|p| preloads.state(p) != Some(PreloadState::Loading))
            {
                log.ready_frame = Some(frame);
            }
        }
        let due = match preload {
            false => frame == SPAWN_FRAME,
            true => log
                .ready_frame
                .is_some_and(|ready| frame == SPAWN_FRAME.max(ready + 10)),
        };
        // Something of the same kind already in the scene, the way a boss comes into a level
        // full of enemies: the pipelines a skinned, morphing creature draws with are made.
        let warming = (frame == WARM_FRAME).then_some(&warm);
        let spawning = (due && log.spawn_frame.is_none()).then_some(&wanted);
        if spawning.is_some() {
            log.spawn_frame = Some(frame);
        }
        if let Some(list) = warming.or(spawning) {
            for (index, prefab) in list.iter().enumerate() {
                let transform =
                    Transform::from_translation(Vec3::new(index as f32 * 6.0 - 3.0, 0.0, 0.0));
                let entity = world.spawn_bundle(transform);
                if world.resource::<EngineRequests>().is_none() {
                    world.insert_resource(EngineRequests::default());
                }
                world
                    .resource_mut::<EngineRequests>()
                    .unwrap()
                    .prefabs
                    .push(PrefabRequest {
                        entity,
                        path: prefab.clone(),
                        transform,
                    });
            }
        }
    });
    // The engine requests' own share of a frame: prefab spawns decode and upload there.
    let before = log.clone();
    app.add_system_to(
        Stage::Update,
        system(move |_: &mut World| {
            before.lock().unwrap().requests_began = Some(std::time::Instant::now());
        })
        .before(ENGINE_REQUESTS),
    );
    let after = log.clone();
    app.add_system_to(
        Stage::Update,
        system(move |world: &mut World| {
            let frame = world.resource::<Time>().map_or(0, Time::frame);
            let mut log = after.lock().unwrap();
            if let Some(began) = log.requests_began.take() {
                log.requests.push((frame, began.elapsed()));
            }
        })
        .after(ENGINE_REQUESTS),
    );
    let mut times: Vec<Duration> = Vec::new();
    app.run_headless_timed(width, height, frames, &mut times)
        .expect("the run finishes");
    let log = log.lock().unwrap();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let median = |range: std::ops::Range<usize>| {
        let mut slice: Vec<f64> = times[range.start.min(times.len())..range.end.min(times.len())]
            .iter()
            .map(|d| ms(*d))
            .collect();
        slice.sort_by(f64::total_cmp);
        slice.get(slice.len() / 2).copied().unwrap_or(0.0)
    };
    let Some(spawn) = log.spawn_frame else {
        eprintln!("never spawned (the preload did not finish in {frames} frames)");
        std::process::exit(1);
    };
    // `Time::frame` counts from 1 and the times from 0.
    let at = spawn as usize - 1;
    let around = median(at.saturating_sub(60)..at.saturating_sub(5));
    let spawned = ms(times[at]);
    println!(
        "{} {}: spawn at frame {spawn}: {spawned:.1} ms ({:.0} fps); the frames around it {around:.1} ms ({:.0} fps)",
        if pack.is_some() { "packed" } else { "loose" },
        if preload { "preloaded" } else { "cold" },
        1000.0 / spawned,
        1000.0 / around,
    );
    if let Some((_, requests)) = log.requests.iter().find(|(frame, _)| *frame == spawn) {
        println!(
            "  of which the engine requests (the spawn): {:.1} ms; the rest (drawing it) {:.1} ms",
            ms(*requests),
            spawned - ms(*requests)
        );
    }
    if let Some(record) = ackee_engine::core::profile::frames()
        .into_iter()
        .find(|record| record.index == spawn)
    {
        for (name, total, count) in record.totals().into_iter().take(40) {
            println!("    {name}: {:.1} ms ({count})", ms(total));
        }
    }
    if let Some(ready) = log.ready_frame {
        let start = PRELOAD_FRAME as usize;
        let worst = times[start..ready as usize]
            .iter()
            .copied()
            .map(ms)
            .fold(0.0, f64::max);
        println!(
            "  preload: asked at frame {PRELOAD_FRAME}, ready at frame {ready} ({} frames); its slowest frame {worst:.1} ms ({:.0} fps), median {:.1} ms",
            ready - PRELOAD_FRAME,
            1000.0 / worst,
            median(start..ready as usize),
        );
    }
}
