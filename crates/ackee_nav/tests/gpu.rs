//! Phase 57e: the navmesh's rasterization on the GPU gives the CPU's bake to the byte, on the
//! fixtures, on triangles placed exactly on cell boundaries, on a rolling terrain with
//! buildings, and through `bake_on` with `--verify`. Skipped with a message where there is no
//! device, unless `ACKEE_REQUIRE_GPU=1`. `--nocapture` prints the timings.

mod common;

use std::time::Instant;

use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use ackee_nav::gpu::{TileJob, bake_gpu, bake_on, rasterize_tiles_gpu};
use ackee_nav::tile::{rasterize_tile, tile_counts, tile_triangles};
use ackee_nav::{AgentType, BakeSettings, NavInput, bake, format};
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

fn same_bake(jobs: &mut GpuJobs, name: &str, input: &NavInput, settings: &BakeSettings) {
    let agents = common::agents();
    let started = Instant::now();
    let cpu = bake(input, settings, &agents);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let gpu = bake_gpu(jobs, input, settings, &agents).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let (a, b) = (format::write(&cpu), format::write(&gpu));
    eprintln!(
        "{name}: {} triangles, {} bytes baked; CPU {cpu_ms:.1} ms, GPU rasterizing {gpu_ms:.1} ms",
        input.triangles.len(),
        a.len()
    );
    assert!(a == b, "{name}: the GPU's bake is not the CPU's");
    assert_eq!(cpu.hash(), gpu.hash());
}

/// A rolling terrain `size` metres square, a vertex every `spacing`, with flat-topped
/// buildings standing on it and a few ramps.
fn terrain(size: f32, spacing: f32, buildings: usize) -> NavInput {
    let mut input = NavInput::default();
    let n = (size / spacing) as u32;
    let height = |x: f32, z: f32| {
        2.0 * (x * 0.05).sin() * (z * 0.04).cos() + 0.7 * (x * 0.31 + z * 0.17).sin()
            - 0.3 * (z * 0.9).cos()
    };
    let mut vertices = Vec::new();
    for j in 0..=n {
        for i in 0..=n {
            let (x, z) = (
                -size / 2.0 + i as f32 * spacing,
                -size / 2.0 + j as f32 * spacing,
            );
            vertices.push(Vec3::new(x, height(x, z), z));
        }
    }
    let mut triangles = Vec::new();
    for j in 0..n {
        for i in 0..n {
            let a = j * (n + 1) + i;
            let (b, c, d) = (a + 1, a + n + 1, a + n + 2);
            triangles.push([a, c, b]);
            triangles.push([b, c, d]);
        }
    }
    input.add_mesh(&vertices, &triangles, ackee_nav::AREA_WALKABLE);
    let mut state = 0x9e37_79b9u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    for _ in 0..buildings {
        let (x, z) = ((next() - 0.5) * size * 0.9, (next() - 0.5) * size * 0.9);
        let (w, d, h) = (3.0 + next() * 12.0, 3.0 + next() * 12.0, 0.4 + next() * 6.0);
        let ground = height(x, z) - 1.0;
        input.add_box(
            Vec3::new(x, ground, z),
            Vec3::new(x + w, ground + 1.0 + h, z + d),
        );
    }
    input
}

fn settings_for(size: f32) -> BakeSettings {
    BakeSettings {
        bounds_min: Vec3::new(-size / 2.0, -20.0, -size / 2.0),
        bounds_max: Vec3::new(size / 2.0, 30.0, size / 2.0),
        ..BakeSettings::default()
    }
}

#[test]
fn the_fixtures_bake_the_same_bytes_on_the_gpu() {
    let Some(mut jobs) = device() else {
        return;
    };
    for tile in [16, 32, 48] {
        same_bake(
            &mut jobs,
            &format!("the two-storey building, tiles of {tile}"),
            &common::two_storey(),
            &common::two_storey_settings(tile),
        );
    }
}

/// Triangles whose corners sit exactly on cell boundaries and on span boundaries, slivers,
/// steep walls and upside-down faces: where a rounding decides a span.
#[test]
fn triangles_on_cell_boundaries_rasterize_the_same() {
    let Some(mut jobs) = device() else {
        return;
    };
    let settings = settings_for(40.0);
    let cs = settings.cell_size;
    let ch = settings.cell_height;
    let mut input = NavInput::default();
    common::ground(&mut input, -20.0, -20.0, 20.0, 20.0);
    let mut state = 12345u64;
    let mut next = move |n: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % n
    };
    let mut vertices = Vec::new();
    let mut triangles = Vec::new();
    for t in 0..4000u32 {
        // Corners on the grid of cells and of span heights, or a hair off it.
        let mut corner = || {
            let x = (next(120) as f32 - 60.0) * cs;
            let z = (next(120) as f32 - 60.0) * cs;
            let y = next(40) as f32 * ch;
            let nudge = match next(4) {
                0 => 0.0,
                1 => 1e-6,
                2 => -1e-6,
                _ => cs * 0.5,
            };
            Vec3::new(x + nudge, y, z - nudge)
        };
        let (a, b) = (corner(), corner());
        let c = match t % 3 {
            // A sliver along a cell boundary.
            0 => Vec3::new(a.x, b.y, b.z),
            _ => corner(),
        };
        let base = vertices.len() as u32;
        vertices.extend([a, b, c]);
        triangles.push([base, base + 1, base + 2]);
    }
    input.add_mesh(&vertices, &triangles, ackee_nav::AREA_WALKABLE);
    same_bake(
        &mut jobs,
        "4,000 triangles on cell boundaries",
        &input,
        &settings,
    );
}

/// A 192 m rolling terrain with sixty buildings, rasterized on the GPU tile by tile, gives
/// every tile's heightfield span for span, and the whole bake byte for byte.
#[test]
fn a_terrain_with_buildings_bakes_the_same_bytes() {
    let Some(mut jobs) = device() else {
        return;
    };
    let input = terrain(192.0, 1.5, 60);
    let settings = settings_for(192.0);
    same_bake(
        &mut jobs,
        "a 192 m terrain with 60 buildings",
        &input,
        &settings,
    );
    // And split finely: the same spans however the job is cut into dispatches.
    jobs.split_finely(97);
    same_bake(
        &mut jobs,
        "the same, split into 97-triangle dispatches",
        &input,
        &settings,
    );
}

/// `bake_on` with `--verify`: the GPU's bake was made and held to the CPU's byte for byte.
/// `auto` keeps the CPU, which is as fast.
#[test]
fn bake_on_verifies_and_auto_keeps_the_cpu() {
    if device().is_none() {
        return;
    }
    let input = common::two_storey();
    let settings = common::two_storey_settings(32);
    let agents = common::agents();
    let (data, ran) = bake_on(&input, &settings, &agents, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(data.hash(), bake(&input, &settings, &agents).hash());
    let (_, ran) = bake_on(&input, &settings, &agents, ToolDevice::Auto, false).unwrap();
    assert!(!ran.on_gpu(), "auto keeps the CPU");
    let (_, ran) = bake_on(&input, &settings, &agents, ToolDevice::Cpu, false).unwrap();
    assert!(!ran.on_gpu());
}

/// The rasterization alone, on the CPU and the GPU, for one agent over every tile of a
/// terrain: what the GPU takes over. Prints the times.
#[test]
fn rasterizing_a_terrain_on_the_gpu_is_measured() {
    let Some(mut jobs) = device() else {
        return;
    };
    let size = 384.0;
    let input = terrain(size, 1.0, 120);
    let settings = settings_for(size);
    let agent = AgentType::human("human");
    let lists = tile_triangles(&input, &settings, 12);
    let (tw, td) = tile_counts(&settings);
    let tiles: Vec<TileJob> = (0..tw * td)
        .map(|t| TileJob {
            agent: 0,
            tx: t % tw,
            tz: t / tw,
        })
        .collect();
    let started = Instant::now();
    let cpu: Vec<_> = ackee_core::tasks::par_map(tiles.clone(), |tile| {
        rasterize_tile(
            &input,
            &lists[(tile.tx + tile.tz * tw) as usize],
            &agent,
            &settings,
            tile.tx,
            tile.tz,
        )
    });
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let agents = [agent];
    rasterize_tiles_gpu(&mut jobs, &input, &lists, &agents, &settings, &tiles[..1]).unwrap();
    let started = Instant::now();
    let gpu = rasterize_tiles_gpu(&mut jobs, &input, &lists, &agents, &settings, &tiles).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "{} tiles, {} triangles on {}: rasterizing on the CPU's pool {cpu_ms:.0} ms, on the \
         GPU {gpu_ms:.0} ms",
        tiles.len(),
        input.triangles.len(),
        jobs.adapter_name()
    );
    for (t, (c, g)) in cpu.iter().zip(&gpu).enumerate() {
        for z in 0..c.depth {
            for x in 0..c.width {
                assert!(
                    c.column(x, z).eq(g.column(x, z)),
                    "tile {t} column ({x}, {z})"
                );
            }
        }
    }
}

/// The roadmap's measure: a 4 × 4 km terrain's tiles baked on the CPU and with the GPU
/// rasterizing, for one walking agent, on a 1 m grid in tiles of 64 cells (4,096 tiles; the
/// default 0.3 m grid would be 80,000). Prints both; the two must be the same bytes.
/// `cargo test --release -p ackee_nav --test gpu -- --ignored --nocapture`.
#[test]
#[ignore = "bakes a 4 x 4 km terrain twice: a minute or so, run by hand"]
fn a_4km_terrain_bakes_on_both() {
    let Some(mut jobs) = device() else {
        return;
    };
    let size = 4096.0;
    let input = terrain(size, 4.0, 2000);
    let settings = BakeSettings {
        cell_size: 1.0,
        tile_size: 64,
        ..settings_for(size)
    };
    let agents = [AgentType::human("human")];
    // The kernel built once before timing.
    bake_gpu(
        &mut jobs,
        &common::two_storey(),
        &common::two_storey_settings(32),
        &agents,
    )
    .unwrap();
    let started = Instant::now();
    let cpu = bake(&input, &settings, &agents);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let gpu = bake_gpu(&mut jobs, &input, &settings, &agents).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "4 x 4 km, {} triangles, {} tiles: CPU {cpu_ms:.0} ms, GPU rasterizing {gpu_ms:.0} ms \
         ({:.2}x)",
        input.triangles.len(),
        tile_counts(&settings).0 * tile_counts(&settings).1,
        cpu_ms / gpu_ms
    );
    assert!(format::write(&cpu) == format::write(&gpu));
}
