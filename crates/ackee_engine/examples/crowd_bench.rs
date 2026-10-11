//! Frame times for a VAT crowd, for `docs/perf.md` (Phases 63b and 67c).
//!
//! Spawns a scene of its own with the engine's loader: a camera over a ground plane, a sun with
//! shadows, and the ragdoll playground's robots (`robots.vat.ron`) as a `vat_crowd` of
//! `--agents` members on a square grid in front of the camera, walking. Each frame steps the
//! crowd by a fixed step, lays it out with the engine's `draw_vat_crowds` (timed on its own, as
//! the CPU's share) and renders it headless with the temporal filter, waiting for the GPU after
//! every frame, then prints the frame times in milliseconds and frames a second, what was drawn
//! and, where the device writes timestamps inside encoders, what each pass cost on the GPU.
//!
//! ```text
//! cargo run --release -p ackee_engine --example crowd_bench -- [--agents 10000]
//!     [--spacing 1.5] [--width 1920] [--height 1080] [--frames 300] [--lod] [--no-shadows]
//!     [--downlevel] [--walk]
//! ```
//!
//! `--lod` gives the crowd a `lod` section (Phase 67c): animation every frame within 25 m,
//! every second baked frame to 60 m and every fourth beyond, an impostor from 80 m, and nobody
//! drawn past 250 m. Without it every member is drawn from the VAT every frame (Phase 63b).
//! `--walk` makes the members agents that walk (Phase 67's `walk` section) instead of a grid
//! playing in place, so the simulation's fixed step is in the frame too. `WGPU_BACKEND` picks
//! the backend.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::core::profile;
use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::render::{AntiAliasing, PostSettings, Tier};
use ackee_engine::scene::format::SceneFile;

struct Options {
    agents: u32,
    spacing: f32,
    width: u32,
    height: u32,
    frames: usize,
    lod: bool,
    shadows: bool,
    downlevel: bool,
    walk: bool,
}

fn options() -> Options {
    let mut options = Options {
        agents: 10_000,
        spacing: 1.5,
        width: 1920,
        height: 1080,
        frames: 300,
        lod: false,
        shadows: true,
        downlevel: false,
        walk: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut number = || -> f64 {
            args.next()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| panic!("{arg} needs a number"))
        };
        match arg.as_str() {
            "--agents" => options.agents = number() as u32,
            "--spacing" => options.spacing = number() as f32,
            "--width" => options.width = number() as u32,
            "--height" => options.height = number() as u32,
            "--frames" => options.frames = number() as usize,
            "--lod" => options.lod = true,
            "--no-shadows" => options.shadows = false,
            "--downlevel" => options.downlevel = true,
            "--walk" => options.walk = true,
            other => panic!("unknown argument {other}"),
        }
    }
    options
}

fn scene(options: &Options) -> String {
    let side = (options.agents as f32).sqrt().ceil() as u32;
    let half = side as f32 * options.spacing * 0.5;
    let lod = match options.lod {
        true => {
            ", lod: Some((near: 25.0, mid: 60.0, cull_distance: 250.0, \
             impostor: Some((distance: 80.0, fade: 8.0, frames: 8, resolution: 64))))"
        }
        false => "",
    };
    let members = match options.walk {
        // Agents walking between the two far corners of the square and back.
        true => format!(
            "walk: Some((agents: {agents}, spawn: (({low}, {low}), ({high}, {high})), \
             area: Some((({wlow}, {wlow}), ({whigh}, {whigh}))), cell: 1.0, \
             goals: [({low}, {high}), ({high}, {low})], walk_clip: \"Walk\", idle_clip: \"Idle\", \
             near: 30.0, far: 80.0, far_interval: 4, seed: 7))",
            agents = options.agents,
            low = -half,
            high = half,
            wlow = -half - 10.0,
            whigh = half + 10.0,
        ),
        false => format!(
            "grid: Some((columns: {side}, rows: {side}, spacing: {}, clip: \"Walk\", seed: 7))",
            options.spacing
        ),
    };
    format!(
        r#"(entities: [
            (
                name: Some("Camera"),
                transform: (translation: (0.0, 6.0, {front}), look_at: Some((0.0, 0.0, {target}))),
                camera: Some((far: 600.0)),
            ),
            (
                name: Some("Sun"),
                transform: (rotation: (-55.0, 30.0, 0.0)),
                directional_light: Some((intensity: 3.0, shadows: {shadows})),
            ),
            (
                name: Some("Ground"),
                transform: (scale: ({ground}, 1.0, {ground})),
                mesh: Some(Plane(uv_repeat: 1.0)),
                material: Some((base_color: (0.3, 0.32, 0.3, 1.0), roughness: 0.9)),
            ),
            (
                name: Some("Crowd"),
                vat_crowd: Some((vat: "robots.vat.ron", shadows: {shadows}, {members}{lod})),
            ),
        ])"#,
        front = half + 4.0,
        target = -half * 0.3,
        shadows = options.shadows,
        ground = half * 2.0 + 40.0,
    )
}

fn main() {
    let options = options();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/ragdoll_playground_assets")
        .canonicalize()
        .expect("the ragdoll playground's assets");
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
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    world.insert_resource(GameAssets {
        root: root.clone(),
        scene: root.join("crowd_bench.ron"),
        save_dir: std::env::temp_dir(),
    });
    world.insert_resource(FixedTime::default());
    let text = scene(&options);
    let file = SceneFile::parse(&text, &root.join("crowd_bench.ron")).expect("the scene parses");
    spawn_scene(&mut world, &file, &root).expect("the scene spawns");
    ackee_engine::scene::hierarchy::propagate_transforms(&mut world);
    let loaded = Instant::now();
    ackee_engine::render_extras::activate_vat_crowds(&mut world);
    ackee_engine::crowds::activate_crowds(&mut world);
    println!(
        "crowd made in {:.0} ms",
        loaded.elapsed().as_secs_f64() * 1000.0
    );

    let mut cpu: Vec<Duration> = Vec::new();
    let mut frame = |world: &mut World, timed: bool| -> Duration {
        let start = Instant::now();
        ackee_engine::crowds::step_crowds(world);
        ackee_engine::render_extras::step_vat_crowds(world);
        let laid = Instant::now();
        ackee_engine::render_extras::draw_vat_crowds(world);
        if timed {
            cpu.push(start.elapsed() - (laid - start));
        }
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
        frame(&mut world, false);
    }
    profile::set_capacity(options.frames + 8);
    profile::set_enabled(true);
    let mut times: Vec<Duration> = Vec::with_capacity(options.frames);
    for index in 0..options.frames {
        profile::begin_frame(index as u64);
        times.push(frame(&mut world, true));
        profile::end_frame();
    }
    for _ in 0..4 {
        frame(&mut world, false);
    }
    profile::set_enabled(false);
    let renderer = world.resource::<Renderer>().unwrap();
    let stats = renderer.stats();
    let info = renderer.info();
    let members = world
        .query_ref::<&ackee_engine::render_extras::VatCrowd>()
        .map(|c| c.members.len())
        .sum::<usize>();
    times.sort();
    cpu.sort();
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let percentile = |p: f64| times[((times.len() - 1) as f64 * p).round() as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let fps = |d: Duration| 1.0 / d.as_secs_f64();
    println!(
        "{} ({}), {:?} tier",
        info.adapter_name, info.backend, info.tier
    );
    println!(
        "{members} members{}{} at {}x{}, shadows {}",
        if options.walk { " walking" } else { "" },
        if options.lod { " with lod" } else { "" },
        options.width,
        options.height,
        if options.shadows { "on" } else { "off" },
    );
    println!(
        "drawn: {} VAT instances in view ({} into the shadows), {} as impostors ({} into the \
         shadows)",
        stats.vat_instances,
        stats.vat_shadow_instances,
        stats.impostor_instances,
        stats.impostor_shadow_instances,
    );
    println!(
        "frame: mean {:.2} ms ({:.0} fps), median {:.2} ms ({:.0} fps), 95th {:.2} ms ({:.0} fps), \
         best {:.2} ms",
        ms(mean),
        fps(mean),
        ms(percentile(0.5)),
        fps(percentile(0.5)),
        ms(percentile(0.95)),
        fps(percentile(0.95)),
        ms(times[0]),
    );
    let cpu_mean = cpu.iter().sum::<Duration>() / cpu.len().max(1) as u32;
    println!(
        "laying the crowd out (draw_vat_crowds): mean {:.3} ms, median {:.3} ms",
        ms(cpu_mean),
        ms(cpu[cpu.len() / 2]),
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
    for (name, total, count) in passes.iter().take(14) {
        println!("  {:<34} {:.3} ms", name, ms(*total / *count));
    }
}
