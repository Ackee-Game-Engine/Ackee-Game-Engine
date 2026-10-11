//! Phase 57f: terrain height brushes as compute dabs. A stroke of raise, lower, smooth and
//! flatten dabs applied on the GPU writes the same heights as on the CPU, sample for sample.
//! Skipped with a message where there is no device (or only FXC on Direct3D 12), unless
//! `ACKEE_REQUIRE_GPU=1`.

use ackee_editor_core::terrain::{Brush, BrushTool, HeightDab, height_dab};
use ackee_editor_core::terrain_gpu::height_dab_gpu;
use ackee_gpu_jobs::GpuJobs;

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

/// A terrain's heights, `side` vertices square, rolling.
fn heights(side: u32) -> Vec<u16> {
    (0..side * side)
        .map(|i| {
            let (x, z) = ((i % side) as f32, (i / side) as f32);
            (20_000.0 + 8_000.0 * (x * 0.031).sin() * (z * 0.027).cos() + 300.0 * (x * 0.4).sin())
                as u16
        })
        .collect()
}

/// A stroke of `count` dabs of every height tool, wandering over the terrain, applied with
/// `apply` (the CPU's or the GPU's dab) to `field`.
fn stroke(
    field: &mut [u16],
    side: u32,
    count: usize,
    mut apply: impl FnMut(&HeightDab, &[u16]) -> Vec<(u32, u32, u16)>,
) {
    let tools = [
        BrushTool::Raise,
        BrushTool::Lower,
        BrushTool::Smooth,
        BrushTool::Flatten,
    ];
    let mut state = 0x2545_f491u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32
    };
    let cell = 0.5f32;
    for i in 0..count {
        let brush = Brush {
            tool: tools[i % tools.len()],
            radius: 2.0 + next() * 14.0,
            strength: 0.2 + next() * 0.8,
            hardness: next(),
            ..Brush::default()
        };
        // The centre between vertices, and now and then exactly on one.
        let mut center = (next() * side as f32, next() * side as f32);
        if i % 7 == 0 {
            center = (center.0.round(), center.1.round());
        }
        let radius = brush.radius.max(cell) / cell;
        let clampi = |v: f32| v.max(0.0).min((side - 1) as f32) as u32;
        let dab = HeightDab {
            brush,
            center,
            cell,
            rate: (brush.strength * (0.5 + next())).min(1.0),
            samples_per_meter: 65535.0 / 120.0,
            start_height: 18_000.0 + next() * 6_000.0,
            vertices: (side, side),
            rect: [
                clampi((center.0 - radius).floor()),
                clampi((center.1 - radius).floor()),
                clampi((center.0 + radius).ceil()),
                clampi((center.1 + radius).ceil()),
            ],
        };
        for (gx, gz, h) in apply(&dab, field) {
            field[(gz * side + gx) as usize] = h;
        }
    }
}

#[test]
fn a_stroke_on_the_gpu_writes_the_cpus_heights() {
    let Some(mut jobs) = device() else {
        return;
    };
    let side = 257;
    let mut cpu = heights(side);
    let mut gpu = cpu.clone();
    let started = std::time::Instant::now();
    stroke(&mut cpu, side, 200, |dab, field| {
        height_dab(dab, |x, z| field[(z * side + x) as usize])
    });
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = std::time::Instant::now();
    stroke(&mut gpu, side, 200, |dab, field| {
        height_dab_gpu(&mut jobs, dab, |x, z| field[(z * side + x) as usize]).unwrap()
    });
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let differing = cpu.iter().zip(&gpu).filter(|(a, b)| a != b).count();
    eprintln!(
        "200 dabs on {}: {differing} of {} heights differ; CPU {cpu_ms:.1} ms, GPU {gpu_ms:.1} ms \
         (a dab each, round trips included)",
        jobs.adapter_name(),
        cpu.len()
    );
    assert_eq!(differing, 0);
    assert!(cpu != heights(side), "the stroke changed the terrain");
}
