//! Event dispatch through the script host: the same component written as a graph and in Rust,
//! each on many entities, updated by `ScriptHost::update`. `cargo bench -p ackee_script_host
//! --bench dispatch`.
//!
//! The component keeps a counter and an accumulated time: it adds the frame time, increments
//! the counter, and resets it through a Branch every 1000 ticks. The Rust one is a module
//! linked into the bench through the Rust SDK, so both pay for what the engine does per
//! component: finding the entities, the callback context and the call. The roadmap's budget
//! for the graph is 10× the native component. `crates/ackee_graph/benches/dispatch.rs`
//! measures the VM alone.
#![expect(
    unsafe_code,
    reason = "a statically linked module is registered through its C entry point"
)]

use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use ackee::prelude::*;
use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// `crates/ackee_graph/benches/dispatch.rs`'s graph.
const GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "count", type: "i32"),
        (name: "elapsed", type: "f32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Tick"),
                (id: 2, key: "self.set.elapsed"),
                (id: 3, key: "math.Add.f32"),
                (id: 4, key: "self.get.elapsed"),
                (id: 5, key: "self.set.count"),
                (id: 6, key: "math.Add.i32", pins: {"B": 1.0}),
                (id: 7, key: "self.get.count"),
                (id: 8, key: "flow.Branch"),
                (id: 9, key: "math.GreaterEqual.i32", pins: {"B": 1000.0}),
                (id: 10, key: "self.set.count", pins: {"Value": 0.0}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (4, "Value"), to: (3, "A")),
                (from: (1, "DeltaSeconds"), to: (3, "B")),
                (from: (3, "Result"), to: (2, "Value")),
                (from: (2, "then"), to: (5, "exec")),
                (from: (7, "Value"), to: (6, "A")),
                (from: (6, "Result"), to: (5, "Value")),
                (from: (5, "then"), to: (8, "exec")),
                (from: (5, "Value"), to: (9, "A")),
                (from: (9, "Result"), to: (8, "Condition")),
                (from: (8, "True"), to: (10, "exec")),
            ],
        ),
    ],
)"#;

/// The same component in Rust.
#[derive(Component, Debug, Default)]
pub struct Ticker {
    #[property]
    count: i32,
    #[property]
    elapsed: f32,
}

impl Behaviour for Ticker {
    fn on_tick(&mut self, _ctx: &mut Context<'_>, dt: f32) {
        self.elapsed += dt;
        self.count += 1;
        if self.count >= 1000 {
            self.count = 0;
        }
    }
}

ackee::module!("bench_rust", [Ticker]);

fn env(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// A world with `entities` entities carrying `type_name`, begun (the first update ran).
fn populate(world: &mut World, host: &mut ScriptHost, type_name: &str, entities: u32) -> Entity {
    let mut first = None;
    for _ in 0..entities {
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(world, entity, type_name)
            .unwrap_or_else(|e| panic!("{e}"));
        first.get_or_insert(entity);
    }
    host.update(world, 0.016);
    first.expect("at least one entity")
}

/// The fastest of `rounds` timings of `frames` updates, per component.
fn time_updates(world: &mut World, host: &mut ScriptHost, frames: u32) -> Duration {
    let start = Instant::now();
    for _ in 0..frames {
        host.update(world, black_box(0.016));
    }
    start.elapsed()
}

fn main() {
    let entities = env("ACKEE_BENCH_ENTITIES", 1000);
    let frames = env("ACKEE_BENCH_FRAMES", 4000);

    let dir = std::env::temp_dir().join(format!("ackee-dispatch-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    std::fs::write(dir.join("Ticker.graph.ron"), GRAPH).expect("the graph file writes");

    let mut graph_world = World::new();
    let mut graph_host = ScriptHost::new();
    graph_host
        .load_graph_module(&mut graph_world, "bench_graph", Path::new(&dir))
        .unwrap_or_else(|e| panic!("{e}"));
    let graph_entity = populate(
        &mut graph_world,
        &mut graph_host,
        "bench_graph.Ticker",
        entities,
    );

    let mut native_world = World::new();
    let mut native_host = ScriptHost::new();
    // SAFETY: the module's entry point is linked into this bench.
    unsafe { native_host.register_static(&mut native_world, "bench_rust", ackee_module_init) }
        .unwrap_or_else(|e| panic!("{e}"));
    let native_entity = populate(
        &mut native_world,
        &mut native_host,
        "bench_rust.Ticker",
        entities,
    );

    // Rounds alternate between the two, and the fastest of each counts, so other work on the
    // machine skews both alike.
    let rounds = env("ACKEE_BENCH_ROUNDS", 10);
    let per_round = (frames / rounds).max(1);
    time_updates(&mut graph_world, &mut graph_host, per_round);
    time_updates(&mut native_world, &mut native_host, per_round);
    let (mut graph_time, mut native_time) = (Duration::MAX, Duration::MAX);
    for _ in 0..rounds {
        graph_time = graph_time.min(time_updates(&mut graph_world, &mut graph_host, per_round));
        native_time = native_time.min(time_updates(&mut native_world, &mut native_host, per_round));
    }

    let count = |world: &World, host: &ScriptHost, entity: Entity, ty: &str| {
        host.get_property(world, entity, ty, "count")
    };
    let graph_count = count(
        &graph_world,
        &graph_host,
        graph_entity,
        "bench_graph.Ticker",
    );
    let native_count = count(
        &native_world,
        &native_host,
        native_entity,
        "bench_rust.Ticker",
    );
    assert!(
        matches!(graph_count, Some(PropertyValue::I32(_))),
        "{graph_count:?}"
    );
    assert_eq!(
        graph_count, native_count,
        "the graph and the native component agree"
    );

    graph_host.unload_all(&mut graph_world);
    native_host.unload_all(&mut native_world);
    let _ = std::fs::remove_dir_all(&dir);

    let calls = f64::from(entities) * f64::from(per_round);
    let per = |d: Duration| d.as_secs_f64() * 1e9 / calls;
    let (graph_ns, native_ns) = (per(graph_time), per(native_time));
    println!("components:      {entities} x {per_round} frames, fastest of {rounds} rounds");
    println!("graph dispatch:  {graph_ns:.1} ns/component");
    println!("native dispatch: {native_ns:.1} ns/component");
    println!("ratio:           {:.1}x", graph_ns / native_ns.max(1e-9));
}
