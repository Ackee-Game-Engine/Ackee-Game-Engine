//! Phase 79b: point graphs on the GPU, held to the CPU reference byte for byte.

use std::sync::atomic::Ordering;

use ackee_gpu_jobs::GpuJobs;
use ackee_pcg::{Heightfield, Library, PointGraph, Run, cells_in, hash_cells};

/// Every node the GPU runs (grid, noise, thin, transform), between CPU nodes.
const MEADOW: &str = r#"(seed: 21, cell: 32.0, nodes: [
    (id: "grid", op: Grid(spacing: 2.0, jitter: 0.9)),
    (id: "flowers", op: Noise(attribute: "n", scale: 23.0, octaves: 4), inputs: ["grid"]),
    (id: "dense", op: Density(attribute: Some("n")), inputs: ["flowers"]),
    (id: "thin", op: Thin, inputs: ["dense"]),
    (id: "turn", op: Transform(yaw: (-180.0, 180.0), scale: (0.5, 1.5), tilt: 12.0, offset: (0.0, 0.05, 0.0), jitter: (0.3, 0.0, 0.3)), inputs: ["thin"]),
    (id: "flat", op: Filter(attribute: "slope", min: 0.0, max: 35.0), inputs: ["turn"]),
    (id: "bloom", op: Spawn(place: [Prefab("prefabs/flower.prefab.ron"), Prefab("prefabs/daisy.prefab.ron")]), inputs: ["flat"]),
    (id: "stones", op: Surface(radius: 6.0)),
    (id: "lie", op: Transform(yaw: (0.0, 360.0), scale: (0.7, 1.4), tilt: 20.0), inputs: ["stones"]),
    (id: "rocks", op: Spawn(place: [Mesh("models/rock.glb")]), inputs: ["lie"]),
])"#;

fn ground() -> Heightfield {
    let n = 257;
    Heightfield {
        origin: [-256.0, -256.0],
        spacing: 4.0,
        size: (n, n),
        heights: (0..n * n)
            .map(|i| ((i % n) as i32 * 3 % 11 + (i / n) as i32 * 5 % 7) as f32 * 0.4)
            .collect(),
        attributes: Default::default(),
    }
}

fn run<'a>(graph: &'a PointGraph, ground: &'a Heightfield, library: &'a Library) -> Run<'a> {
    Run {
        graph,
        seed: graph.seed,
        ground,
        library,
        bounds: None,
    }
}

#[test]
fn the_gpu_gives_the_cpus_bytes_and_verify_holds_it_to_them() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    if jobs.compiles_with_fxc() {
        eprintln!("skipped: Direct3D 12 without DXC keeps point graphs on the CPU");
        return;
    }
    let (graph, ground, library) = (
        PointGraph::parse(MEADOW).unwrap(),
        ground(),
        Library::default(),
    );
    let cells = cells_in(graph.cell, [-128.0, -96.0, 160.0, 128.0]);
    let run = run(&graph, &ground, &library);
    let cpu = run.cells_cpu(&cells).unwrap();
    let gpu = run.cells_gpu(&mut jobs, &cells).unwrap();
    let instances: usize = cpu.iter().map(|c| c.instances.len()).sum();
    assert!(instances > 5000, "{instances}");
    for (g, c) in gpu.iter().zip(&cpu) {
        assert_eq!(g.to_bytes(), c.to_bytes(), "cell {:?}", c.cell);
    }
    assert_eq!(hash_cells(&gpu), hash_cells(&cpu));

    // Split into dispatches of 97 points, the same bytes.
    jobs.split_finely(97);
    let split = run.cells_gpu(&mut jobs, &cells).unwrap();
    assert_eq!(split, cpu);
    assert!(jobs.last_job().unwrap().dispatches > 1);
    jobs.split_finely(u32::MAX);

    // `--verify` runs both and passes.
    let (verified, ran) = run.cells_on_jobs(&mut jobs, true, &cells).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(verified, cpu);

    // A noise kernel wrong by a little fails `--verify`, naming the cell.
    ackee_pcg::gpu::BREAK_NOISE_FOR_TEST.store(true, Ordering::SeqCst);
    let broken = run.cells_on_jobs(&mut jobs, true, &cells);
    ackee_pcg::gpu::BREAK_NOISE_FOR_TEST.store(false, Ordering::SeqCst);
    let error = broken.unwrap_err();
    assert!(
        error.contains("not the CPU's") && error.contains("cell"),
        "{error}"
    );
}

/// What the GPU saves: a large batch of cells on each, in ms (and the rate as fps, were it a
/// frame's work).
#[test]
fn a_large_batch_on_each_device() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    if jobs.compiles_with_fxc() {
        return;
    }
    // Only the grid and the point-wise nodes: what the GPU runs.
    let graph = PointGraph::parse(
        r#"(seed: 4, cell: 64.0, nodes: [
            (id: "grid", op: Grid(spacing: 1.0, jitter: 1.0)),
            (id: "n", op: Noise(attribute: "n", scale: 30.0, octaves: 5), inputs: ["grid"]),
            (id: "d", op: Density(attribute: Some("n")), inputs: ["n"]),
            (id: "thin", op: Thin, inputs: ["d"]),
            (id: "turn", op: Transform(yaw: (0.0, 360.0), scale: (0.8, 1.2)), inputs: ["thin"]),
            (id: "grass", op: Spawn(place: [Mesh("models/tuft.glb")]), inputs: ["turn"]),
        ])"#,
    )
    .unwrap();
    let (ground, library) = (ackee_pcg::Plane(0.0), Library::default());
    let run = Run {
        graph: &graph,
        seed: 4,
        ground: &ground,
        library: &library,
        bounds: None,
    };
    // Warm the pipelines and the dispatch sizes.
    let warm = cells_in(64.0, [0.0, 0.0, 256.0, 256.0]);
    run.cells_gpu(&mut jobs, &warm).unwrap();
    for side in [512.0, 1024.0] {
        let cells = cells_in(64.0, [0.0, 0.0, side, side]);
        let time = |f: &mut dyn FnMut()| {
            let t = std::time::Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1000.0
        };
        let mut cpu = Vec::new();
        let cpu_ms = time(&mut || cpu = run.cells_cpu(&cells).unwrap());
        let mut gpu = Vec::new();
        let gpu_ms = time(&mut || gpu = run.cells_gpu(&mut jobs, &cells).unwrap());
        assert_eq!(gpu, cpu);
        let points = cells.len() * 64 * 64;
        eprintln!(
            "{} cells, {points} grid points on {}: CPU {cpu_ms:.1} ms ({:.1} fps), GPU {gpu_ms:.1} ms ({:.1} fps)",
            cells.len(),
            jobs.adapter_name(),
            1000.0 / cpu_ms,
            1000.0 / gpu_ms
        );
    }
}
