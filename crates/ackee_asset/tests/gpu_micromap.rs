//! Phase 57g: opacity micromaps baked with the GPU looking at the texels give the CPU's bake
//! byte for byte -- on leaves over a small atlas and a large one, triangles that tile past the
//! texture's edge, slivers, and a budget that forces the levels down -- and how long each
//! took. Skipped with a message where there is no device, unless `ACKEE_REQUIRE_GPU=1`.

use std::time::Instant;

use ackee_asset::gpu_micromap::{bake_gpu, bake_on};
use ackee_geometry::micromap::{AlphaPlane, BakeInput, BakeSettings, bake};
use ackee_gpu_jobs::{GpuJobs, ToolDevice};

/// An atlas of `size` texels a side holding a disc of alpha with a ragged edge, and `count`
/// triangles over it: leaf cards of every size, some tiling past the edge, a few slivers.
fn leaves(size: u32, count: usize) -> (AlphaPlane, Vec<[f32; 2]>, Vec<u32>) {
    let alpha = (0..size * size)
        .map(|i| {
            let (x, y) = (
                (i % size) as f32 / size as f32 - 0.5,
                (i / size) as f32 / size as f32 - 0.5,
            );
            let r = (x * x + y * y).sqrt() * (1.0 + 0.2 * (y.atan2(x) * 7.0).sin());
            (255.0 * (1.0 - r / 0.45).clamp(0.0, 1.0)) as u8
        })
        .collect();
    let plane = AlphaPlane {
        width: size,
        height: size,
        alpha,
    };
    let mut state = 0x9e37_79b9u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    let mut uvs = Vec::new();
    for i in 0..count {
        let (cu, cv) = (next() * 3.0 - 1.0, next() * 3.0 - 1.0);
        let scale = 0.01 + next() * next() * 1.2;
        let corner = |next: &mut dyn FnMut() -> f32| {
            [cu + (next() - 0.5) * scale, cv + (next() - 0.5) * scale]
        };
        let a = corner(&mut next);
        let b = corner(&mut next);
        let c = match i % 17 {
            // A sliver.
            0 => [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5 + 1e-6],
            _ => corner(&mut next),
        };
        uvs.extend([a, b, c]);
    }
    let indices = (0..uvs.len() as u32).collect();
    (plane, uvs, indices)
}

fn same_bake(jobs: &mut GpuJobs, name: &str, input: &BakeInput<'_>, settings: &BakeSettings) {
    let started = Instant::now();
    let cpu = bake(input, settings);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    // Once to build the kernel, once timed.
    bake_gpu(jobs, input, settings).unwrap();
    let started = Instant::now();
    let gpu = bake_gpu(jobs, input, settings).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let stats = cpu.stats();
    eprintln!(
        "{name}: {} triangles, {} micromaps, {} micro-triangles, {} bytes; CPU pool \
         {cpu_ms:.1} ms, GPU {gpu_ms:.1} ms",
        stats.triangles, stats.micromaps, stats.micro_triangles, stats.bytes
    );
    assert!(gpu == cpu, "{name}: the GPU's bake is not the CPU's");
}

#[test]
fn leaves_bake_the_same_micromaps_on_the_gpu() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    for (size, count) in [(16, 4000), (64, 4000), (256, 2000)] {
        let (plane, uvs, indices) = leaves(size, count);
        let input = BakeInput {
            uvs: &uvs,
            indices: &indices,
            alpha: Some(&plane),
            base_alpha: 0.9,
            cutoff: 0.5,
        };
        same_bake(
            &mut jobs,
            &format!("{count} leaves on a {size}-texel atlas"),
            &input,
            &BakeSettings::default(),
        );
        same_bake(
            &mut jobs,
            "the same within a 4 KB budget",
            &input,
            &BakeSettings {
                budget: 4096,
                ..BakeSettings::default()
            },
        );
    }
}

/// `bake_on` with `--verify`: the GPU looked at the texels and its micromap was held to the
/// CPU's byte for byte; `auto` takes the GPU, since the path is identical.
#[test]
fn bake_on_verifies_and_auto_takes_the_gpu() {
    if GpuJobs::for_tests().is_none() {
        return;
    }
    let (plane, uvs, indices) = leaves(32, 500);
    let input = BakeInput {
        uvs: &uvs,
        indices: &indices,
        alpha: Some(&plane),
        base_alpha: 1.0,
        cutoff: 0.4,
    };
    let settings = BakeSettings::default();
    let (micromap, ran) = bake_on(&input, &settings, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(micromap, bake(&input, &settings));
    let (_, ran) = bake_on(&input, &settings, ToolDevice::Auto, false).unwrap();
    assert!(ran.on_gpu());
}

/// A large bake, timed: 200,000 leaves on the eighth mip of a 16K atlas (64 texels), the size
/// a forest's cards bake at. `cargo test -p ackee_asset --test gpu_micromap -- --ignored`.
#[test]
#[ignore = "bakes 200,000 triangles twice: run by hand"]
fn a_forest_of_leaves_is_measured() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let (plane, uvs, indices) = leaves(64, 200_000);
    let input = BakeInput {
        uvs: &uvs,
        indices: &indices,
        alpha: Some(&plane),
        base_alpha: 1.0,
        cutoff: 0.5,
    };
    same_bake(
        &mut jobs,
        "200,000 leaves",
        &input,
        &BakeSettings::default(),
    );
}
