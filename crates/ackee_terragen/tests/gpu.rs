//! The generator graph's GPU path (51b): the editor's live preview, held to the CPU reference
//! within `ackee_terragen::gpu::TOLERANCE`.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use ackee_terragen::Rect;
use ackee_terragen::gpu::{TOLERANCE, fields_on_gpu, preview};
use ackee_terragen::graph::{Graph, Images};

const GRAPH: &str = r#"(
    seed: 23,
    world_size: 1536.0,
    height_range: 320.0,
    tiles: (3, 2),
    nodes: [
        (name: "base", op: Fbm(frequency: 3.0, octaves: 6)),
        (name: "peaks", op: Ridged(frequency: 2.0, octaves: 5)),
        (name: "puffs", op: Billow(frequency: 5.0, octaves: 3)),
        (name: "cells", op: Worley(frequency: 9.0, jitter: 0.8)),
        (name: "island", op: IslandFalloff(radius: 0.25, power: 1.5)),
        (name: "hill", op: Mountain(center: (0.6, 0.3), radius: 0.15, height: 0.4)),
        (name: "hole", op: Crater(center: (0.3, 0.4), radius: 0.08, depth: 0.1, rim: 0.05)),
        (name: "slope", op: Ramp(from: (0.0, 0.0), to: (1.0, 0.6))),
        (name: "mix", op: Lerp(a: "base", b: "peaks", t: "island")),
        (name: "lumpy", op: Add(a: "mix", b: "hill")),
        (name: "holed", op: Add(a: "lumpy", b: "hole")),
        (name: "cut", op: Mask(input: "holed", mask: "slope", otherwise: "puffs")),
        (name: "land", op: Multiply(a: "cut", b: "island")),
        (name: "shaped", op: Curve(input: "land", points: [(0.0, 0.0), (0.3, 0.2), (0.6, 0.7), (1.0, 0.9)])),
        (name: "flat", op: Plateau(input: "shaped", height: 0.6, sharpness: 3.0)),
        (name: "warped", op: DomainWarp(input: "flat", frequency: 3.0, strength: 0.008, curl: true)),
        (name: "eroded", op: HydraulicErosion(input: "warped", settings: (iterations: 24))),
        (name: "settled", op: ThermalErosion(input: "eroded", iterations: 6, angle: 36.0)),
        (name: "soft", op: Blur(input: "settled", radius: 2)),
        (name: "steps", op: Terrace(input: "soft", steps: 12, sharpness: 0.3)),
        (name: "levelled", op: Level(input: "steps", in_min: 0.05, in_max: 0.95)),
        (name: "kept", op: Clamp(input: "levelled", min: 0.0, max: 1.0)),
        (name: "flow", op: FlowAccumulation(input: "settled")),
        (name: "rivers", op: RiverCarve(input: "kept", threshold: 0.75, depth: 0.004)),
        (name: "steep", op: Slope(input: "rivers", min: 35.0, max: 90.0)),
        (name: "high", op: Height(input: "rivers", min: 0.5, max: 1.0, blend: 0.05)),
        (name: "bumps", op: Curvature(input: "rivers")),
        (name: "worn", op: Wear(before: "warped", eroded: "eroded")),
        (name: "laid", op: Deposition(before: "warped", eroded: "eroded")),
        (name: "rough", op: Scale(input: "cells", scale: 0.5, offset: 0.1)),
        (name: "biomes", op: Biomes(height: "rivers", moisture: "flow", table: (biomes: [
            (name: "wet", moisture: (0.7, 1.0)),
            (name: "low", altitude: (0.0, 0.4)),
            (name: "high"),
        ]))),
    ],
    outputs: (
        height: "rivers",
        splat: [(layer: 1, mask: "worn"), (layer: 2, mask: "steep"), (layer: 3, mask: "high")],
        biome: Some("biomes"),
        flow: Some("flow"),
    ),
)"#;

fn jobs() -> Option<GpuJobs> {
    match GpuJobs::new() {
        Ok(jobs) => Some(jobs),
        Err(error) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: {error}");
            None
        }
        Err(error) => panic!("no GPU for the tools: {error}"),
    }
}

/// Every node of a graph that uses every kind the GPU runs (and a biome table it leaves to the
/// CPU), on three tiles: within the stated tolerance of the CPU at every sample.
#[test]
fn a_seed_gives_the_same_tiles_on_cpu_and_gpu_within_the_tolerance() {
    let Some(mut jobs) = jobs() else {
        return;
    };
    let graph = Graph::parse(GRAPH).unwrap();
    let prepared = graph.prepare(&Images::new()).unwrap();
    let names: Vec<&str> = graph
        .nodes
        .iter()
        .map(|n| n.name.as_str())
        .filter(|n| *n != "biomes")
        .collect();
    let mut worst = 0.0f64;
    for (x, z) in [(1, 1), (0, 0), (2, 1)] {
        let rect = Rect::tile(x, z);
        let cpu = prepared.fields(rect, &names).unwrap();
        let gpu = fields_on_gpu(&prepared, &mut jobs, rect, &names).unwrap();
        for name in &names {
            let (a, b) = (&cpu[*name], &gpu[*name]);
            assert_eq!(a.rect(), b.rect());
            let difference = a
                .data
                .iter()
                .zip(&b.data)
                .map(|(p, q)| (f64::from(*p) - f64::from(*q)).abs())
                .fold(0.0, f64::max);
            assert!(
                difference <= TOLERANCE,
                "`{name}` on tile ({x}, {z}) is {difference:e} from the CPU's"
            );
            worst = worst.max(difference);
        }
        // Biomes are indices: a sample on a range's edge may fall the other side, and only a
        // few do.
        let both = [
            prepared.fields(rect, &["biomes"]).unwrap(),
            fields_on_gpu(&prepared, &mut jobs, rect, &["biomes"]).unwrap(),
        ];
        let differing = both[0]["biomes"]
            .data
            .iter()
            .zip(&both[1]["biomes"].data)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing * 1000 < both[0]["biomes"].data.len(),
            "{differing} biome samples differ"
        );
    }
    println!("worst difference from the CPU: {worst:e} (tolerance {TOLERANCE:e})");
}

/// The preview asks for the GPU, verifies it against the CPU, and says where it ran.
#[test]
fn the_preview_runs_on_the_gpu_and_is_held_to_the_cpu() {
    if jobs().is_none() {
        return;
    }
    let graph = Graph::parse(GRAPH).unwrap();
    let prepared = graph.prepare(&Images::new()).unwrap();
    let rect = Rect::new(100, 120, 300, 200);
    let (fields, ran) =
        preview(&prepared, rect, &["rivers", "steep"], ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu(), "{ran:?}");
    assert_eq!(fields["rivers"].rect(), rect);
    // On the CPU when asked, with the same answer the reference gives.
    let (cpu, ran) = preview(&prepared, rect, &["rivers"], ToolDevice::Cpu, false).unwrap();
    assert!(!ran.on_gpu());
    assert_eq!(
        cpu["rivers"],
        prepared.fields(rect, &["rivers"]).unwrap()["rivers"]
    );
}
