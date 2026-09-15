//! Event dispatch cost: a Tick event run by the VM against the same logic as a native Rust
//! component. `cargo bench -p ackee_graph --bench dispatch`.
//!
//! The graph keeps a counter and an accumulated time: it adds the frame time, increments the
//! counter, and resets it through a Branch every 1000 ticks. The roadmap's budget is 10× the
//! native cost; the engine-level comparison (through the script host) follows with the third
//! module language.

use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use ackee_graph::vm::{self, NoHost, Value};
use ackee_graph::{EventOp, GraphAsset, NodeRegistry};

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
#[derive(Default)]
struct Native {
    count: i32,
    elapsed: f32,
}

impl Native {
    #[inline(never)]
    fn tick(&mut self, delta: f32) {
        self.elapsed += delta;
        self.count += 1;
        if self.count >= 1000 {
            self.count = 0;
        }
    }
}

fn time(mut f: impl FnMut()) -> Duration {
    let start = Instant::now();
    f();
    start.elapsed()
}

fn main() {
    let asset =
        GraphAsset::parse(GRAPH, Path::new("bench.graph.ron")).expect("the bench graph parses");
    let output = asset.compile(&NodeRegistry::with_builtins());
    let program = vm::Program::new(output.graph.expect("the bench graph compiles"));
    let tick = program.event(&EventOp::Tick).expect("a Tick event");
    let mut instance = program.instantiate();
    let mut native = Native::default();

    let events: u32 = std::env::var("ACKEE_BENCH_EVENTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2_000_000);
    let args = [Value::F32(0.016)];
    // Warm up both.
    for _ in 0..10_000 {
        vm::fire(&program, &mut instance, &mut NoHost, tick, &args).expect("the graph runs");
        native.tick(black_box(0.016));
    }

    // Rounds alternate between the two, and the fastest of each counts, so other work on the
    // machine skews both alike.
    let rounds = 10;
    let per_round = (events / rounds).max(1);
    let (mut graph_time, mut native_time) = (Duration::MAX, Duration::MAX);
    for _ in 0..rounds {
        graph_time = graph_time.min(time(|| {
            for _ in 0..per_round {
                vm::fire(
                    black_box(&program),
                    &mut instance,
                    &mut NoHost,
                    tick,
                    black_box(&args),
                )
                .expect("the graph runs");
            }
        }));
        native_time = native_time.min(time(|| {
            for _ in 0..per_round {
                native.tick(black_box(0.016));
            }
        }));
    }
    assert_eq!(
        instance.variable(&program, "count"),
        Some(&Value::I32(native.count)),
        "the graph and the native component agree"
    );

    let per = |d: Duration| d.as_secs_f64() * 1e9 / f64::from(per_round);
    let (graph_ns, native_ns) = (per(graph_time), per(native_time));
    println!("events:          {per_round}, fastest of {rounds} rounds");
    println!("graph dispatch:  {graph_ns:.1} ns/event");
    println!("native dispatch: {native_ns:.2} ns/event");
    println!("ratio:           {:.1}x", graph_ns / native_ns.max(1e-9));
}
