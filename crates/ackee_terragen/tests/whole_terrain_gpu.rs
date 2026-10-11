//! Phase 57f: a whole terrain generated on the GPU, not only previews -- the highlands
//! sample's stack (its generator graph with erosion and rivers, splines, rules and scatter)
//! rebuilt with the generator on the GPU, every height within `gpu::TOLERANCE` of the CPU's
//! build, and how long each took. Skipped with a message where there is no device, unless
//! `ACKEE_REQUIRE_GPU=1`.

use std::path::Path;
use std::time::Instant;

use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use ackee_terragen::gpu::TOLERANCE;
use ackee_terragen::stack::{StackContext, tile_height_difference};
use ackee_terrain::{TerrainAsset, TerrainManifest};

fn root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The highlands' terrain as `ackee terrain build` loads it: its manifest and stack, and the
/// size and height its generator graph gives.
fn highlands() -> Option<(std::path::PathBuf, TerrainAsset, StackContext)> {
    let manifest_path = root().join("samples/highlands_assets/terrain/highlands.terrain.ron");
    let manifest = TerrainManifest::load(&manifest_path).ok()?;
    let (world_size, height_range) =
        ackee_terragen::build::dimensions_from_stack(&manifest_path, &manifest)?;
    let mut asset = TerrainAsset::new(manifest.tiles, manifest.layers.clone());
    asset.manifest = manifest;
    let context = StackContext::load(
        &manifest_path,
        &asset.manifest.stack,
        asset.manifest.tiles,
        world_size,
        height_range,
    )
    .ok()?;
    Some((manifest_path, asset, context))
}

#[test]
fn the_highlands_built_on_the_gpu_are_within_tolerance_of_the_cpus() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let Some((_, asset, mut context)) = highlands() else {
        panic!("the highlands sample's terrain is in the repository");
    };
    let stack = asset.manifest.stack.clone();
    let mut cpu = asset.clone();
    let started = Instant::now();
    context.forget_prepared();
    context.rebuild(&mut cpu, None).unwrap();
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    // The generator's kernels built once, then timed.
    context.prepare_gpu(&stack, &mut jobs).unwrap();
    context.forget_prepared();
    let mut gpu = asset.clone();
    let started = Instant::now();
    context.prepare_gpu(&stack, &mut jobs).unwrap();
    let prepare_ms = started.elapsed().as_secs_f64() * 1000.0;
    context.rebuild(&mut gpu, None).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    context.forget_prepared();
    let worst = tile_height_difference(&gpu, &cpu);
    let allowed = (TOLERANCE * 65535.0).ceil() as u32 + 1;
    let same = gpu
        .manifest
        .tile_coords()
        .filter(|&(x, z)| gpu.tile(x, z) == cpu.tile(x, z))
        .count();
    eprintln!(
        "the highlands ({} tiles) on {}: heights up to {worst} samples apart (allowed \
         {allowed}), {same} tiles identical; CPU build {cpu_ms:.0} ms, GPU build {gpu_ms:.0} ms \
         (the generator {prepare_ms:.0} ms of it)",
        gpu.manifest.tile_count(),
        jobs.adapter_name()
    );
    assert!(worst <= allowed);
    // And through `rebuild_on` with `--verify`, on the shared device.
    let mut checked = asset.clone();
    let (_, ran) = context
        .rebuild_on(&mut checked, None, ToolDevice::Gpu, true)
        .unwrap();
    assert!(ran.on_gpu());
    // `auto` keeps the CPU: its tiles are the ones the manifest's hashes are of.
    let mut auto = asset.clone();
    let (_, ran) = context
        .rebuild_on(&mut auto, None, ToolDevice::Auto, false)
        .unwrap();
    assert!(!ran.on_gpu());
    assert!(auto == cpu);
}

/// The highlands' generator graph alone, prepared over the whole terrain (2049 × 2049
/// samples, erosion and river carving included) on the CPU and on the GPU: the fields within
/// the tolerance, and how long each took.
#[test]
fn the_highlands_generator_is_prepared_on_the_gpu() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let path = root().join("samples/highlands_assets/terrain/highlands.terraingen.ron");
    let graph =
        ackee_terragen::graph::Graph::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let images = std::sync::Arc::new(ackee_terragen::graph::Images::new());
    let started = Instant::now();
    let cpu = graph
        .prepare_with(images.clone(), ackee_terragen::Mode::Auto)
        .unwrap();
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    graph.prepare_gpu(images.clone(), &mut jobs).unwrap();
    let started = Instant::now();
    let gpu = graph.prepare_gpu(images, &mut jobs).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let rect = graph.terrain_rect();
    let (a, b) = (cpu.region(rect).unwrap(), gpu.region(rect).unwrap());
    let worst = a
        .height
        .data
        .iter()
        .zip(&b.height.data)
        .fold(0.0f32, |m, (x, y)| m.max((x - y).abs()));
    eprintln!(
        "the highlands' generator over {} x {} samples on {}: heights up to {worst:.2e} apart; \
         CPU {cpu_ms:.0} ms, GPU {gpu_ms:.0} ms",
        rect.width,
        rect.height,
        jobs.adapter_name()
    );
    assert!(f64::from(worst) <= TOLERANCE);
}
