//! The crowd's fixed step on its own, for `docs/perf.md` (Phase 67a): the same agents stepped as
//! an `ackee_crowd::Crowd` holding them in slots of its own (how the engine stepped them before
//! 67a) and as entities with a `CrowdAgent` each (how it steps them now), with no renderer.
//!
//! The walking crowd is `crowd_bench --walk`'s: `--agents` agents on a square, walking between
//! two far corners, with the camera at the square's front edge deciding the bands. Both ways
//! give the same bits (`agents_are_entities_and_step_as_a_plain_crowd_does`); this prints what
//! each costs, as the median of `--frames` steps after ten, in ms and fps.
//!
//! ```text
//! cargo run --release -p ackee_engine --example crowd_step_bench -- [--agents 10000]
//!     [--spacing 1.5] [--frames 300]
//! ```
//!
//! `ACKEE_THREADS=1` runs it on one thread.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::crowds::{CrowdSim, crowd_agents, step_crowds};
use ackee_engine::game::{GameAssets, spawn_scene};
use ackee_engine::prelude::*;
use ackee_engine::scene::format::SceneFile;

struct Options {
    agents: u32,
    spacing: f32,
    frames: usize,
}

fn options() -> Options {
    let mut options = Options {
        agents: 10_000,
        spacing: 1.5,
        frames: 300,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().unwrap_or_default();
        match arg.as_str() {
            "--agents" => options.agents = value.parse().expect("a number of agents"),
            "--spacing" => options.spacing = value.parse().expect("a spacing in metres"),
            "--frames" => options.frames = value.parse().expect("a number of frames"),
            other => panic!("unknown option {other}"),
        }
    }
    options
}

fn scene(options: &Options) -> String {
    let side = (options.agents as f32).sqrt().ceil() as u32;
    let half = side as f32 * options.spacing * 0.5;
    format!(
        r#"(entities: [
            (
                name: Some("Camera"),
                transform: (translation: (0.0, 6.0, {front})),
                camera: Some((far: 600.0)),
            ),
            (
                name: Some("Crowd"),
                vat_crowd: Some((vat: "robots.vat.ron", walk: Some((agents: {agents},
                    spawn: (({low}, {low}), ({high}, {high})),
                    area: Some((({wlow}, {wlow}), ({whigh}, {whigh}))), cell: 1.0,
                    goals: [({low}, {high}), ({high}, {low})], walk_clip: "Walk", idle_clip: "Idle",
                    near: 30.0, far: 80.0, far_interval: 4, seed: 7)))),
            ),
        ])"#,
        agents = options.agents,
        front = half + 4.0,
        low = -half,
        high = half,
        wlow = -half - 10.0,
        whigh = half + 10.0,
    )
}

fn median(mut values: Vec<Duration>) -> Duration {
    values.sort();
    values[values.len() / 2]
}

fn ms(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1e3;
    format!("{ms:7.2} ms ({:7.1} fps)", 1e3 / ms)
}

fn main() {
    let options = options();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/ragdoll_playground_assets")
        .canonicalize()
        .expect("the ragdoll playground's assets");
    let mut world = World::new();
    world.insert_resource(GameAssets {
        root: root.clone(),
        scene: root.join("crowd_step_bench.ron"),
        save_dir: std::env::temp_dir(),
    });
    let file = SceneFile::parse(&scene(&options), &root.join("crowd_step_bench.ron"))
        .expect("the scene parses");
    spawn_scene(&mut world, &file, &root).expect("the scene spawns");
    ackee_engine::render_extras::activate_vat_crowds(&mut world);
    ackee_engine::crowds::activate_crowds(&mut world);
    let crowd = world
        .query_ref::<(Entity, &CrowdSim)>()
        .map(|(e, _)| e)
        .next()
        .expect("the crowd walks");

    // The same agents in a plain crowd, with the camera where the engine's step finds it.
    let sim = world.get::<CrowdSim>(crowd).unwrap();
    let mut plain = ackee_crowd::Crowd::new(*sim.settings(), sim.solver.walkable().clone());
    for (_, agent) in crowd_agents(&world, crowd) {
        plain.add(agent.position, agent.goal);
    }
    let side = (options.agents as f32).sqrt().ceil();
    let camera = ackee_crowd::Vec2::new(0.0, side * options.spacing * 0.5 + 4.0);
    let step = 1.0 / 60.0;

    println!(
        "crowd step, {} agents, {} frames, {} threads",
        options.agents,
        options.frames,
        ackee_engine::core::tasks::thread_count()
    );
    let mut slots = Vec::new();
    let mut entities = Vec::new();
    for frame in 0..options.frames + 10 {
        let started = Instant::now();
        plain.step(step, &[camera]);
        let a = started.elapsed();
        let started = Instant::now();
        step_crowds(&mut world);
        let b = started.elapsed();
        if frame >= 10 {
            slots.push(a);
            entities.push(b);
        }
    }
    let engine_hash = {
        let agents = crowd_agents(&world, crowd);
        ackee_crowd::hash_agents(agents.iter().map(|(id, a)| (*id, a)))
    };
    println!("agents in slots (before 67a)   {}", ms(median(slots)));
    println!("agents as entities (67a)       {}", ms(median(entities)));
    println!(
        "same bits: {}",
        if engine_hash == plain.hash() {
            "yes"
        } else {
            "NO"
        }
    );
}
