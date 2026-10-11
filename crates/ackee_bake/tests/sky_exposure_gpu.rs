//! Phase 57d: the sky-exposure map's rays traced on the GPU give the CPU's map to the byte --
//! a shed on flat ground, and hills with sheds, walls and a scatter of loose triangles over
//! them -- and `bake_over_on` with `--verify`. Skipped with a message where there is no
//! device, unless `ACKEE_REQUIRE_GPU=1`. `--nocapture` prints the timings.

use std::time::Instant;

use ackee_bake::bvh::{Bvh, Triangle};
use ackee_bake::sky_exposure::{SkyExposureSettings, TerrainTarget, bake_over, terrain_occluders};
use ackee_bake::sky_exposure_gpu::{bake_over_gpu, bake_over_on};
use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use ackee_terrain::{TerrainAsset, TerrainLayer, TerrainLayout};
use glam::Vec3;

/// The tests' device, where its kernels build: on Direct3D 12 they need DXC (FXC takes
/// minutes over exact arithmetic), and the tests are skipped with a message without it.
fn device() -> Option<GpuJobs> {
    let jobs = GpuJobs::for_tests()?;
    if jobs.compiles_with_fxc() {
        eprintln!(
            "skipped: {} compiles with FXC; set WGPU_DX12_COMPILER=dxc",
            jobs.adapter_name()
        );
        return None;
    }
    Some(jobs)
}

fn quad(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> [Triangle; 2] {
    [
        Triangle {
            a,
            b,
            c,
            material: 0,
        },
        Triangle {
            a,
            b: c,
            c: d,
            material: 0,
        },
    ]
}

/// A shed `side` metres square and `height` tall at `(x, z)` on ground at `y`: four walls and
/// a roof.
fn shed(x: f32, y: f32, z: f32, side: f32, height: f32) -> Vec<Triangle> {
    let h = side / 2.0;
    let at = |dx: f32, dy: f32, dz: f32| Vec3::new(x + dx, y + dy, z + dz);
    let mut out = Vec::new();
    out.extend(quad(
        at(-h, height, -h),
        at(h, height, -h),
        at(h, height, h),
        at(-h, height, h),
    ));
    for (nx, nz) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        let (ax, az) = (h * nx - h * nz, h * nz - h * nx);
        let (bx, bz) = (h * nx + h * nz, h * nz + h * nx);
        out.extend(quad(
            at(ax, 0.0, az),
            at(bx, 0.0, bz),
            at(bx, height, bz),
            at(ax, height, az),
        ));
    }
    out
}

fn same_map(
    jobs: &mut GpuJobs,
    name: &str,
    bvh: &Bvh,
    target: &TerrainTarget<'_, TerrainAsset>,
    settings: &SkyExposureSettings,
) {
    let started = Instant::now();
    let cpu = bake_over(bvh, target, settings);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    // Once to build the kernel, once timed.
    bake_over_gpu(jobs, bvh, target, settings).unwrap();
    let started = Instant::now();
    let gpu = bake_over_gpu(jobs, bvh, target, settings).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let rays = cpu.exposure.len() as u64 * u64::from(settings.rays);
    eprintln!(
        "{name}: {} cells, {rays} rays, {} triangles; CPU {cpu_ms:.0} ms, GPU {gpu_ms:.0} ms",
        cpu.exposure.len(),
        bvh.triangles().len()
    );
    let differing = cpu
        .exposure
        .iter()
        .zip(&gpu.exposure)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 0, "{name}: {differing} cells differ");
    assert!(cpu == gpu, "{name}: the maps differ");
}

#[test]
fn a_shed_on_flat_ground_maps_the_same_bytes() {
    let Some(mut jobs) = device() else {
        return;
    };
    let terrain = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 0);
    let target = TerrainTarget {
        origin: Vec3::ZERO,
        layout: TerrainLayout {
            tiles: (1, 1),
            world_size: 64.0,
            height_scale: 32.0,
        },
        source: &terrain,
    };
    let settings = SkyExposureSettings {
        cell_size: 1.0,
        ..Default::default()
    };
    let bvh = Bvh::new(shed(0.0, 0.0, 0.0, 8.0, 3.0));
    same_map(&mut jobs, "a shed on flat ground", &bvh, &target, &settings);
    // No occluders at all: every cell open.
    same_map(
        &mut jobs,
        "no occluders",
        &Bvh::new(Vec::new()),
        &target,
        &settings,
    );
}

/// Hills 128 m across with their own coarse occluder, sheds and walls standing on them, and
/// loose triangles at every angle: rays graze edges and slip between triangles.
#[test]
fn hills_with_sheds_map_the_same_bytes() {
    let Some(mut jobs) = device() else {
        return;
    };
    let terrain = TerrainAsset::from_heights((2, 2), vec![TerrainLayer::new("grass")], |x, z| {
        let (x, z) = (x as f32, z as f32);
        let h =
            0.5 + 0.25 * (x * 0.02).sin() * (z * 0.015).cos() + 0.1 * (x * 0.07 + z * 0.05).sin();
        (h * 30_000.0) as u16
    });
    let layout = TerrainLayout {
        tiles: (2, 2),
        world_size: 128.0,
        height_scale: 32.0,
    };
    let target = TerrainTarget {
        origin: Vec3::new(10.0, -5.0, -20.0),
        layout,
        source: &terrain,
    };
    let mut triangles = Vec::new();
    terrain_occluders(&target, &mut triangles);
    let mut state = 0x1234_5678u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    for _ in 0..40 {
        let (x, z) = (
            10.0 + (next() - 0.5) * 120.0,
            -20.0 + (next() - 0.5) * 120.0,
        );
        triangles.extend(shed(
            x,
            5.0 + next() * 4.0,
            z,
            2.0 + next() * 8.0,
            2.0 + next() * 6.0,
        ));
    }
    for _ in 0..600 {
        let c = Vec3::new(
            10.0 + (next() - 0.5) * 120.0,
            8.0 + next() * 12.0,
            -20.0 + (next() - 0.5) * 120.0,
        );
        let mut corner = || c + Vec3::new(next() - 0.5, next() - 0.5, next() - 0.5) * 6.0;
        let (a, b, d) = (corner(), corner(), corner());
        triangles.push(Triangle {
            a,
            b,
            c: d,
            material: 0,
        });
    }
    let bvh = Bvh::new(triangles);
    let settings = SkyExposureSettings {
        cell_size: 0.5,
        ..Default::default()
    };
    same_map(&mut jobs, "hills with sheds", &bvh, &target, &settings);
}

/// A roof tiled with triangles whose corners stand exactly over the cells' centres, where the
/// rays start: steep rays meet it at and beside its corners and edges, which is where the
/// GPU's own floats cannot decide and the exact arithmetic does.
#[test]
fn a_roof_with_corners_over_every_cell_maps_the_same_bytes() {
    let Some(mut jobs) = device() else {
        return;
    };
    let terrain = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 0);
    let target = TerrainTarget {
        origin: Vec3::ZERO,
        layout: TerrainLayout {
            tiles: (1, 1),
            world_size: 64.0,
            height_scale: 32.0,
        },
        source: &terrain,
    };
    let settings = SkyExposureSettings {
        cell_size: 0.5,
        rays: 64,
        ..Default::default()
    };
    // Corners on the cells' centres (the cells start at -32, half a metre apart), a metre
    // apart, the roof 2 m up and sloping a little so no ray meets it square.
    let mut triangles = Vec::new();
    let at = |i: i32, j: i32| {
        let (x, z) = (-31.75 + i as f32, -31.75 + j as f32);
        Vec3::new(x, 2.0 + 0.01 * (x + z), z)
    };
    for j in 0..40 {
        for i in 0..40 {
            if (i * 7 + j * 3) % 5 == 0 {
                continue;
            }
            triangles.extend(quad(at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)));
        }
    }
    let bvh = Bvh::new(triangles);
    same_map(
        &mut jobs,
        "a roof over every cell",
        &bvh,
        &target,
        &settings,
    );
}

/// `bake_over_on` with `--verify` traced on the GPU and held it to the CPU's map byte for
/// byte; `auto` takes the GPU, since the path is identical.
#[test]
fn bake_over_on_verifies() {
    if device().is_none() {
        return;
    }
    let terrain = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 0);
    let target = TerrainTarget {
        origin: Vec3::ZERO,
        layout: TerrainLayout {
            tiles: (1, 1),
            world_size: 64.0,
            height_scale: 32.0,
        },
        source: &terrain,
    };
    let settings = SkyExposureSettings {
        cell_size: 2.0,
        ..Default::default()
    };
    let bvh = Bvh::new(shed(0.0, 0.0, 0.0, 8.0, 3.0));
    let (map, ran) = bake_over_on(&bvh, &target, &settings, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(map, bake_over(&bvh, &target, &settings));
    let (_, ran) = bake_over_on(&bvh, &target, &settings, ToolDevice::Auto, false).unwrap();
    assert!(
        ran.on_gpu(),
        "auto takes an identical path where there is a GPU"
    );
}

/// A 1 km terrain at the bake's own default (a cell a metre, 32 rays a cell: a million cells
/// and 33 million rays) with three hundred sheds on its hills, on both devices: the same bytes,
/// and how long each took. `cargo test --release -p ackee_bake --test sky_exposure_gpu --
/// --ignored --nocapture`.
#[test]
#[ignore = "traces 33 million rays twice: run by hand"]
fn a_kilometre_of_hills_maps_the_same_bytes() {
    let Some(mut jobs) = device() else {
        return;
    };
    let terrain = TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("grass")], |x, z| {
        let (x, z) = (x as f32, z as f32);
        let h =
            0.5 + 0.3 * (x * 0.004).sin() * (z * 0.003).cos() + 0.05 * (x * 0.03 + z * 0.02).sin();
        (h * 30_000.0) as u16
    });
    let target = TerrainTarget {
        origin: Vec3::ZERO,
        layout: TerrainLayout {
            tiles: (4, 4),
            world_size: 1024.0,
            height_scale: 120.0,
        },
        source: &terrain,
    };
    let mut triangles = Vec::new();
    terrain_occluders(&target, &mut triangles);
    let query = ackee_terrain::TerrainQuery::new(target.layout, &terrain);
    let mut state = 0x9e37_79b9u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    for _ in 0..300 {
        let (x, z) = ((next() - 0.5) * 1000.0, (next() - 0.5) * 1000.0);
        let ground = query.height_at(x, z).unwrap_or(0.0);
        triangles.extend(shed(x, ground, z, 4.0 + next() * 10.0, 3.0 + next() * 5.0));
    }
    let bvh = Bvh::new(triangles);
    same_map(
        &mut jobs,
        "a kilometre of hills with 300 sheds",
        &bvh,
        &target,
        &SkyExposureSettings::default(),
    );
}
