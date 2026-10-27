//! 76b and 76c: custom modules on the CPU (through the graph VM, the same at any thread count)
//! and on the GPU (through the material compiler, held to the CPU evaluator), the smoke column
//! against its reference images, and neighbour queries.
//!
//! The GPU halves skip (pass with a message) when no adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set. `ACKEE_BLESS=1` writes the smoke reference images from the CPU.

use std::path::{Path, PathBuf};

use ackee_fx::cpu::{CpuModule, CpuStack, ParticleIo};
use ackee_fx::gpu::{GpuModule, ParticleIn};
use ackee_fx::grid::{GrayImage, Smoke, SmokeSettings, neighbours_cpu, neighbours_gpu};
use ackee_fx::{GridDesc, cpu};
use ackee_gpu_jobs::GpuJobs;
use ackee_graph::GraphAsset;

/// A CPU update module: the particle is pushed sideways by a swirl that turns with its height
/// and its own random number, and slowed a little; it dies above three metres.
const SWIRL: &str = r#"(
    version: 1,
    kind: FunctionLibrary,
    functions: [
        (
            name: "Update",
            inputs: [
                (name: "position", type: "vec3"),
                (name: "velocity", type: "vec3"),
                (name: "random", type: "f32"),
                (name: "delta", type: "f32"),
            ],
            outputs: [
                (name: "velocity", type: "vec3"),
                (name: "kill", type: "bool"),
            ],
            flags: [pure],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "math.Break.vec3"),
                (id: 3, key: "math.Multiply.f32", pins: {"B": 3.0}),
                (id: 4, key: "math.Add.f32"),
                (id: 5, key: "math.Sin.f32"),
                (id: 6, key: "math.Cos.f32"),
                (id: 7, key: "math.Make.vec3"),
                (id: 8, key: "math.Scale.vec3"),
                (id: 9, key: "math.Add.vec3"),
                (id: 10, key: "math.Scale.vec3", pins: {"Scale": 0.98}),
                (id: 11, key: "math.Greater.f32", pins: {"B": 3.0}),
                (id: 12, key: "function.Return"),
            ],
            links: [
                (from: (1, "then"), to: (12, "exec")),
                (from: (1, "position"), to: (2, "Value")),
                (from: (2, "Y"), to: (3, "A")),
                (from: (3, "Result"), to: (4, "A")),
                (from: (1, "random"), to: (4, "B")),
                (from: (4, "Result"), to: (5, "Value")),
                (from: (4, "Result"), to: (6, "Value")),
                (from: (5, "Result"), to: (7, "X")),
                (from: (6, "Result"), to: (7, "Z")),
                (from: (7, "Result"), to: (8, "Value")),
                (from: (1, "delta"), to: (8, "Scale")),
                (from: (1, "velocity"), to: (9, "A")),
                (from: (8, "Result"), to: (9, "B")),
                (from: (9, "Result"), to: (10, "Value")),
                (from: (10, "Result"), to: (12, "velocity")),
                (from: (2, "Y"), to: (11, "A")),
                (from: (11, "Result"), to: (12, "kill")),
            ],
        ),
    ],
)"#;

fn swirl() -> CpuModule {
    let asset = GraphAsset::parse(SWIRL, Path::new("swirl.graph.ron")).unwrap();
    CpuModule::compile(&asset, "swirl.graph.ron", "Update").unwrap_or_else(|e| panic!("{e}"))
}

fn particles(n: u32) -> Vec<ParticleIo> {
    (0..n)
        .map(|id| ParticleIo {
            position: [
                cpu::random(id) - 0.5,
                cpu::random(id + 50_000) * 2.0,
                cpu::random(id + 90_000) - 0.5,
            ],
            velocity: [0.0, 1.0 + cpu::random(id + 7), 0.0],
            age: 0.0,
            lifetime: 2.0,
            id,
            kill: false,
        })
        .collect()
}

#[test]
fn a_cpu_module_gives_the_same_particles_at_any_thread_count() {
    let module = swirl();
    let mut runs = Vec::new();
    for threads in [1, 2, 3, 4, 8] {
        let mut stack = CpuStack::new(Vec::new(), vec![module.clone()]);
        let mut state = particles(10_000);
        for _ in 0..60 {
            stack.advance(&mut state, 1.0 / 60.0, threads).unwrap();
            // The engine moves them between steps; here, as the module's velocity says.
            for p in &mut state {
                for k in 0..3 {
                    p.position[k] += p.velocity[k] / 60.0;
                }
            }
        }
        runs.push((threads, state));
    }
    let (_, first) = &runs[0];
    assert!(
        first.iter().any(|p| p.velocity[0] != 0.0),
        "the swirl moved nothing"
    );
    assert!(
        first.iter().any(|p| p.kill),
        "nothing rose past three metres"
    );
    for (threads, run) in &runs[1..] {
        let same = run.iter().zip(first).all(|(a, b)| {
            a.kill == b.kill
                && a.velocity.map(f32::to_bits) == b.velocity.map(f32::to_bits)
                && a.position.map(f32::to_bits) == b.position.map(f32::to_bits)
        });
        assert!(same, "{threads} threads gave different particles");
    }
}

#[test]
fn a_cpu_module_runs_on_the_fixed_step_whatever_the_frame_time() {
    let module = swirl();
    // Two seconds as 120 frames of 1/60 s and as frames of uneven length.
    let mut even = CpuStack::new(Vec::new(), vec![module.clone()]);
    let mut uneven = CpuStack::new(Vec::new(), vec![module]);
    let (mut a, mut b) = (particles(64), particles(64));
    let mut steps = (0, 0);
    for _ in 0..120 {
        steps.0 += even.advance(&mut a, 1.0 / 60.0, 1).unwrap();
    }
    for frame in 0..80 {
        let delta = if frame % 2 == 0 {
            1.0 / 30.0
        } else {
            1.0 / 60.0
        };
        steps.1 += uneven.advance(&mut b, delta, 1).unwrap();
    }
    assert_eq!(steps, (120, 120));
    assert_eq!(a, b);
}

/// A GPU module: the particle's colour pulled towards an ember orange by noise over where it is,
/// its size from its life and its own random number, and a sideways sway with the time.
const EMBERS: &str = r#"(
    version: 1,
    kind: Material,
    event_graphs: [
        (
            name: "Material",
            nodes: [
                (id: 1, key: "material.FunctionInput", settings: {"name": "Position"}),
                (id: 2, key: "material.FunctionInput", settings: {"name": "Life"}),
                (id: 3, key: "material.FunctionInput", settings: {"name": "Random"}),
                (id: 4, key: "material.FunctionInput", settings: {"name": "Color"}),
                (id: 5, key: "material.FunctionInput", settings: {"name": "Time"}),
                (id: 6, key: "material.Noise", pins: {"Scale": 2.0}, settings: {"octaves": 2.0}),
                (id: 7, key: "material.Vector", settings: {"value": [1.0, 0.45, 0.1, 1.0]}),
                (id: 8, key: "material.Lerp"),
                (id: 9, key: "material.Multiply"),
                (id: 10, key: "material.Sin"),
                (id: 11, key: "material.Multiply", pins: {"B": 0.1}),
                (id: 12, key: "material.OneMinus"),
                (id: 20, key: "material.FunctionOutput", settings: {"name": "Color"}),
                (id: 21, key: "material.FunctionOutput", settings: {"name": "Size"}),
                (id: 22, key: "material.FunctionOutput", settings: {"name": "Offset"}),
            ],
            links: [
                (from: (1, "Out"), to: (6, "Position")),
                (from: (4, "Out"), to: (8, "A")),
                (from: (7, "RGBA"), to: (8, "B")),
                (from: (6, "Out"), to: (8, "Alpha")),
                (from: (2, "Out"), to: (12, "X")),
                (from: (12, "Out"), to: (9, "A")),
                (from: (3, "Out"), to: (9, "B")),
                (from: (5, "Out"), to: (10, "X")),
                (from: (10, "Out"), to: (11, "A")),
                (from: (8, "Out"), to: (20, "In")),
                (from: (9, "Out"), to: (21, "In")),
                (from: (11, "Out"), to: (22, "In")),
            ],
        ),
    ],
)"#;

fn embers() -> GpuModule {
    let asset = GraphAsset::parse(EMBERS, Path::new("embers.matgraph.ron")).unwrap();
    GpuModule::compile(&asset, "embers.matgraph.ron").unwrap_or_else(|e| panic!("{e}"))
}

fn gpu_particles(n: u32) -> Vec<ParticleIn> {
    (0..n)
        .map(|id| ParticleIn {
            position: [
                cpu::random(id) * 4.0 - 2.0,
                cpu::random(id + 1) * 3.0,
                cpu::random(id + 2) * 4.0 - 2.0,
            ],
            velocity: [0.0, 1.0, 0.0],
            color: [0.9, 0.9, 0.8, 1.0],
            age: cpu::random(id + 3) * 1.5,
            lifetime: 1.5,
            size: 0.2,
            random: cpu::random(id + 4),
        })
        .collect()
}

#[test]
fn a_gpu_module_compiles_through_the_material_compiler_and_validates() {
    let module = embers();
    assert_eq!(module.outputs, ["Color", "Size", "Offset"]);
    assert!(module.kernel.contains("fn graph_function_2"));
    assert!(module.instructions > 0);
    // The CPU reference does what the graph says.
    let out = module.run_cpu(&gpu_particles(4), 0.25);
    for (p, o) in gpu_particles(4).iter().zip(&out) {
        let life = p.age / p.lifetime;
        assert!(((1.0 - life) * p.random - o[1][0]).abs() < 1e-6);
        assert!((0.25f32.sin() * 0.1 - o[2][0]).abs() < 1e-6);
    }
}

#[test]
fn a_gpu_module_refuses_what_a_particle_cannot_read() {
    let sampled = EMBERS.replace(
        "(id: 7, key: \"material.Vector\", settings: {\"value\": [1.0, 0.45, 0.1, 1.0]}),",
        "(id: 7, key: \"material.TextureSample\", settings: {\"texture\": \"base_color\"}),",
    );
    let asset = GraphAsset::parse(&sampled, Path::new("bad.matgraph.ron")).unwrap();
    let error = GpuModule::compile(&asset, "bad.matgraph.ron").unwrap_err();
    assert!(error.contains("cannot sample textures"), "{error}");
    let unknown = EMBERS.replace("{\"name\": \"Life\"}", "{\"name\": \"Mood\"}");
    let asset = GraphAsset::parse(&unknown, Path::new("bad.matgraph.ron")).unwrap();
    let error = GpuModule::compile(&asset, "bad.matgraph.ron").unwrap_err();
    assert!(error.contains("not a particle input"), "{error}");
}

#[test]
fn a_gpu_module_matches_its_cpu_reference_under_verify() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let module = embers();
    let particles = gpu_particles(20_000);
    let compare = |gpu: &Vec<Vec<[f32; 4]>>, cpu: &Vec<Vec<[f32; 4]>>| {
        let worst = ackee_fx::gpu::worst_difference(gpu, cpu);
        println!("embers: worst relative difference {worst:e}");
        if worst <= ackee_fx::gpu::TOLERANCE {
            Ok(())
        } else {
            Err(format!("{worst:e}"))
        }
    };
    let task = ackee_gpu_jobs::Task {
        name: "fx module",
        equivalence: ackee_gpu_jobs::Equivalence::Within(f64::from(ackee_fx::gpu::TOLERANCE)),
        compare: &compare,
    };
    let (out, ran) = ackee_gpu_jobs::run_on(
        &mut jobs,
        true,
        &task,
        |jobs| module.run_gpu(jobs, &particles, 0.7),
        || module.run_cpu(&particles, 0.7),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(ran.on_gpu());
    assert_eq!(out.len(), particles.len());
    if let Some(stats) = jobs.last_job() {
        println!(
            "embers: 20,000 particles in {:.3} ms",
            stats.dispatch_ms.iter().sum::<f32>()
        );
    }
}

fn reference(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/reference")
        .join(name)
}

/// The column: 60 steps of 1/30 s from a still grid.
fn column(cells: [u32; 3]) -> SmokeSettings {
    SmokeSettings::column(&GridDesc {
        cells,
        cell_size: 0.1,
        iterations: 24,
        ..Default::default()
    })
}

const STEPS: u32 = 60;
const DT: f32 = 1.0 / 30.0;

fn check_column(name: &str, cells: [u32; 3]) {
    let settings = column(cells);
    let mut cpu = Smoke::new(settings);
    let started = std::time::Instant::now();
    for _ in 0..STEPS {
        cpu.step_cpu(DT);
    }
    let cpu_ms = started.elapsed().as_secs_f32() * 1000.0;
    let image = cpu.image();
    let path = reference(name);
    if std::env::var_os("ACKEE_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, image.to_pgm()).unwrap();
    }
    let reference = GrayImage::from_pgm(
        &std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap();
    // The CPU reference is plain f32 arithmetic: the same image wherever it runs, to a level.
    let (worst, _) = image.compare(&reference, 1).unwrap();
    assert!(
        worst <= 1,
        "{name}: the CPU's column moved from its reference by {worst}"
    );
    let lit = reference.pixels.iter().filter(|&&p| p > 8).count();
    assert!(
        lit > reference.pixels.len() / 20,
        "{name}: the column is too faint ({lit})"
    );
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let mut gpu = Smoke::new(settings);
    let started = std::time::Instant::now();
    gpu.step_gpu(&mut jobs, DT, STEPS)
        .unwrap_or_else(|e| panic!("{e}"));
    let gpu_ms = started.elapsed().as_secs_f32() * 1000.0;
    let image = gpu.image();
    let (worst, over) = image.compare(&reference, 2).unwrap();
    println!(
        "{name}: {STEPS} steps of {} cells, CPU {cpu_ms:.1} ms ({:.2} ms a step), GPU {gpu_ms:.1} \
         ms ({:.2} ms a step, {:.0} steps a second) with the read-back; worst {worst} levels, \
         {over} pixels past 2",
        settings.count(),
        cpu_ms / STEPS as f32,
        gpu_ms / STEPS as f32,
        STEPS as f32 * 1000.0 / gpu_ms.max(1e-3),
    );
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        std::fs::write(Path::new(&dir).join(format!("gpu_{name}")), image.to_pgm()).unwrap();
    }
    assert!(
        worst <= 8 && over * 200 <= image.pixels.len(),
        "{name}: the GPU's column is {worst} levels from the reference, {over} pixels past 2"
    );
}

#[test]
fn a_2d_smoke_column_matches_its_reference_image() {
    check_column("smoke_column_2d.pgm", [48, 96, 1]);
}

#[test]
fn a_3d_smoke_column_matches_its_reference_image() {
    check_column("smoke_column_3d.pgm", [24, 48, 24]);
}

#[test]
fn neighbour_queries_on_the_gpu_find_what_the_cpu_finds() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    // Positions on a 1/1024 grid, so every squared distance is exact and the GPU's fused
    // arithmetic cannot move a pair across the radius.
    let positions: Vec<[f32; 3]> = (0..4000u32)
        .map(|i| {
            let q = |x: f32| (x * 1024.0).floor() / 1024.0;
            [
                q(cpu::random(i) * 3.0),
                q(cpu::random(i + 10_000) * 3.0),
                q(cpu::random(i + 20_000) * 3.0),
            ]
        })
        .collect();
    let radius = 0.25;
    let reference = neighbours_cpu(&positions, radius);
    let started = std::time::Instant::now();
    let found = neighbours_gpu(&mut jobs, &positions, radius).unwrap_or_else(|e| panic!("{e}"));
    println!(
        "neighbours: 4,000 particles on the GPU in {:.2} ms with the read-back",
        started.elapsed().as_secs_f32() * 1000.0
    );
    assert_eq!(found.len(), reference.len());
    let mut worst = 0.0f32;
    for (i, (a, b)) in found.iter().zip(&reference).enumerate() {
        assert_eq!(a.count, b.count, "particle {i}");
        let scale = b.density.abs().max(1e-9);
        worst = worst.max((a.density - b.density).abs() / scale);
    }
    assert!(worst < 1e-4, "densities differ by {worst:e}");
    assert!(reference.iter().map(|n| n.count).sum::<u32>() > 4000);
}
