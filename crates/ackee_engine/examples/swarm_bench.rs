//! The swarm's flocking at scale, as systems and as behaviours, for `docs/perf.md` (Phase 26).
//!
//! Loads `samples/swarm_rust` (built in release) into a world of its own and spawns `--agents`
//! agents twice: once as data (`Transform` and `Boid`, moved by the module's `bin`, `steer` and
//! `fly` systems), once as behaviours (`BoidBehaviour` on each, with one `Flockmaster` building
//! the grid through the engine API). It runs the Update stage `--frames` times each way, as the
//! engine's schedule runs it, and prints the medians in milliseconds and frames a second: the
//! flocking step (the three systems' own times, or the behaviours' update) and the whole stage.
//!
//! ```text
//! cargo build --release -p swarm_rust
//! cargo run --release -p ackee_engine --example swarm_bench -- [--agents 50000] [--frames 120]
//!     [--module target/release/swarm_rust.dll]
//! ```
//!
//! `ACKEE_THREADS=1` runs it on one thread.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ackee_engine::ScriptHost;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Transform;
use ackee_engine::schedule::{Schedule, Stage, system};

struct Options {
    agents: u32,
    frames: usize,
    module: PathBuf,
}

fn options() -> Options {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let mut options = Options {
        agents: 50_000,
        frames: 120,
        module: target.join("release").join(format!(
            "{}swarm_rust{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        )),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().unwrap_or_default();
        match arg.as_str() {
            "--agents" => options.agents = value.parse().expect("a number of agents"),
            "--frames" => options.frames = value.parse().expect("a number of frames"),
            "--module" => options.module = PathBuf::from(value),
            other => panic!("unknown option {other}"),
        }
    }
    options
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

fn unit(x: u32) -> f32 {
    (hash(x) >> 8) as f32 / 16_777_216.0
}

/// A world with the module loaded and `agents` agents spawned the given way.
fn world(options: &Options, behaviours: bool) -> World {
    let mut world = World::new();
    world.insert_resource(ackee_engine::core::Time::default());
    world.insert_resource(ackee_engine::core::FixedTime::default());
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &options.module)
        .unwrap_or_else(|e| panic!("loading {}: {e}", options.module.display()));
    let (component, velocity_field) = match behaviours {
        true => ("swarm_rust.BoidBehaviour", "velocity"),
        false => ("swarm_rust.Boid", "velocity"),
    };
    let side = (options.agents as f32).sqrt().ceil() as u32;
    for i in 0..options.agents {
        let x = (i % side) as f32 / side as f32 * 68.0 - 34.0;
        let z = (i / side) as f32 / side as f32 * 68.0 - 34.0;
        let entity: Entity = world.spawn_bundle(Transform {
            translation: ackee_engine::core::math::Vec3::new(x, 2.0 + unit(i) * 5.0, z),
            ..Transform::default()
        });
        host.add_script(&mut world, entity, component).unwrap();
        let velocity = [unit(i ^ 3) * 6.0 - 3.0, 0.0, unit(i ^ 4) * 6.0 - 3.0];
        host.set_property(
            &mut world,
            entity,
            component,
            velocity_field,
            PropertyValue::Vec3(velocity),
        )
        .unwrap();
        host.set_property(
            &mut world,
            entity,
            component,
            "seed",
            PropertyValue::U32(hash(i)),
        )
        .unwrap();
    }
    if behaviours {
        let master = world.spawn();
        host.add_script(&mut world, master, "swarm_rust.Flockmaster")
            .unwrap();
    }
    world.insert_resource(host);
    world
}

fn median(mut values: Vec<Duration>) -> Duration {
    values.sort();
    values[values.len() / 2]
}

fn ms(d: Duration) -> String {
    let ms = d.as_secs_f64() * 1e3;
    format!("{ms:8.2} ms ({:7.1} fps)", 1e3 / ms)
}

fn main() {
    let options = options();
    println!(
        "swarm flocking, {} agents, {} frames, {} threads",
        options.agents,
        options.frames,
        ackee_engine::core::tasks::thread_count()
    );
    let mut results = Vec::new();
    for behaviours in [false, true] {
        let mut world = world(&options, behaviours);
        let mut schedule = Schedule::new();
        // The behaviours' update, as the scripts plugin runs it; the module's systems join the
        // stage after it.
        schedule.add_system(
            Stage::Update,
            system(|world: &mut World| {
                let dt = world
                    .resource::<ackee_engine::core::Time>()
                    .map_or(0.0, |t| t.delta_secs());
                world.resource_scope::<ScriptHost, _>(|world, host| host.update(world, dt));
            })
            .label("scripts"),
        );
        const FLOCKING: [&str; 3] = ["swarm_rust.bin", "swarm_rust.steer", "swarm_rust.fly"];
        let mut stage = Vec::new();
        let mut flocking = Vec::new();
        let mut each: Vec<Vec<Duration>> = vec![Vec::new(); FLOCKING.len()];
        for frame in 0..options.frames + 10 {
            world
                .resource_mut::<ackee_engine::core::Time>()
                .unwrap()
                .update_with_delta(Duration::from_secs_f64(1.0 / 60.0));
            let started = Instant::now();
            schedule.run_stage(Stage::Update, &mut world);
            let took = started.elapsed();
            if frame < 10 {
                continue;
            }
            stage.push(took);
            let host = world.resource::<ScriptHost>().unwrap();
            let mut systems = 0.0;
            for summary in host.systems() {
                if let Some(i) = FLOCKING.iter().position(|l| *l == summary.label) {
                    each[i].push(Duration::from_secs_f64(summary.last_ms / 1e3));
                    systems += summary.last_ms;
                }
            }
            flocking.push(match behaviours {
                // The behaviours' update is the whole flocking step.
                true => took,
                false => Duration::from_secs_f64(systems / 1e3),
            });
        }
        let (flock, whole) = (median(flocking), median(stage));
        println!(
            "{:<11} flocking step {}   whole Update stage {}",
            if behaviours { "behaviours" } else { "systems" },
            ms(flock),
            ms(whole)
        );
        if !behaviours {
            for (label, times) in FLOCKING.iter().zip(each) {
                println!("    {label:<18} {}", ms(median(times)));
            }
        }
        results.push(flock);
    }
    println!(
        "behaviours take {:.1}x the systems' time",
        results[1].as_secs_f64() / results[0].as_secs_f64()
    );
}
