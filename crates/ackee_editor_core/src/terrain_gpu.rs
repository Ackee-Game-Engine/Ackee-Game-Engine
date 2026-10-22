//! Terrain height brushes as compute dabs (Phase 57f): the CPU keeps the authoritative tiles
//! and the undo history, and a dab's new heights come from the GPU, the same heights to the
//! sample. Every operation of [`crate::terrain::height_dab`] -- the distance's square root,
//! the brush's falloff, raise, lower, smooth and flatten, the rounding to a height sample -- is
//! done in `ackee_gpu_jobs::SOFT_F32`'s exact arithmetic, the CPU's operations in its order.
//! A noise dab (whose lattice hash is 64-bit) and a GPU that cannot run the dab are the CPU's.

use ackee_gpu_jobs::{Binding, GpuJobs, KERNEL_PRELUDE, SOFT_F32};

use crate::terrain::{BrushTool, HeightDab, RAISE_METERS, height_dab};

const DAB_WGSL: &str = r#"
struct Params {
    // The rectangle the dab changes, and the one its heights were read over (a vertex more on
    // each side, clipped to the terrain).
    gx0: u32, gz0: u32, width: u32, height: u32,
    rx0: u32, rz0: u32, read_width: u32, read_height: u32,
    vertices_x: u32, vertices_z: u32, tool: u32, p0: u32,
    // Float bits.
    center_x: u32, center_z: u32, cell: u32, rate: u32,
    raise: u32, samples_per_meter: u32, start_height: u32, radius: u32,
    hardness: u32, p1: u32, p2: u32, p3: u32,
}
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> heights: array<u32>;
// The new height, or 0xffffffff where the dab leaves the vertex alone.
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

const ZERO: u32 = 0u;
const ONE: u32 = 0x3f800000u;
const TWO: u32 = 0x40000000u;
const THREE: u32 = 0x40400000u;
const MIN_RADIUS: u32 = 0x3a83126fu;  // 1e-3
const MAX_HEIGHT: u32 = 0x477fff00u;  // 65535.0

fn height_at(gx: u32, gz: u32) -> u32 {
    let i = (gz - params.rz0) * params.read_width + (gx - params.rx0);
    return sf_from_u32(heights[i]);
}

// `Brush::weight`.
fn weight(distance: u32) -> u32 {
    let radius = sf_max_num(params.radius, MIN_RADIUS);
    let r = sf_div(distance, radius);
    if (sf_ge(r, ONE)) { return ZERO; }
    let inner = sf_min_num(sf_max_num(params.hardness, ZERO), ONE);
    if (sf_le(r, inner)) { return ONE; }
    let t = sf_div(sf_sub(ONE, r), sf_sub(ONE, inner));
    return sf_mul(sf_mul(t, t), sf_sub(THREE, sf_mul(TWO, t)));
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = slice.offset + id.x;
    if (i >= slice.count) { return; }
    let gx = params.gx0 + i % params.width;
    let gz = params.gz0 + i / params.width;
    let dx = sf_sub(sf_from_u32(gx), params.center_x);
    let dz = sf_sub(sf_from_u32(gz), params.center_z);
    let distance = sf_mul(sf_sqrt(sf_add(sf_mul(dx, dx), sf_mul(dz, dz))), params.cell);
    let w = weight(distance);
    if (sf_le(w, ZERO)) { out[i] = 0xffffffffu; return; }
    let h = height_at(gx, gz);
    let push = sf_mul(sf_mul(sf_mul(w, params.rate), params.raise), params.samples_per_meter);
    var new_height: u32;
    switch params.tool {
        case 0u: { new_height = sf_add(h, push); }
        case 1u: { new_height = sf_sub(h, push); }
        case 2u: {
            var sum = ZERO;
            var count = ZERO;
            for (var oz = -1; oz <= 1; oz++) {
                for (var ox = -1; ox <= 1; ox++) {
                    let nx = i32(gx) + ox;
                    let nz = i32(gz) + oz;
                    if (nx >= 0 && nz >= 0 && nx < i32(params.vertices_x)
                        && nz < i32(params.vertices_z)) {
                        sum = sf_add(sum, height_at(u32(nx), u32(nz)));
                        count = sf_add(count, ONE);
                    }
                }
            }
            new_height = sf_add(h, sf_mul(sf_sub(sf_div(sum, count), h),
                                          sf_min_num(sf_mul(w, params.rate), ONE)));
        }
        default: {
            new_height = sf_add(h, sf_mul(sf_sub(params.start_height, h),
                                          sf_min_num(sf_mul(w, params.rate), ONE)));
        }
    }
    // `.round().clamp(0.0, 65535.0) as u16`.
    let rounded = sf_round(new_height);
    out[i] = sf_to_u32(sf_min_num(sf_max_num(rounded, ZERO), MAX_HEIGHT));
}
"#;

/// [`height_dab`] as a compute dab on a GPU the caller holds: the same heights to the sample.
/// A noise dab is refused (its lattice hash is 64-bit); its caller takes the CPU's.
pub fn height_dab_gpu(
    jobs: &mut GpuJobs,
    dab: &HeightDab,
    height: impl Fn(u32, u32) -> u16,
) -> Result<Vec<(u32, u32, u16)>, String> {
    let tool = match dab.brush.tool {
        BrushTool::Raise => 0u32,
        BrushTool::Lower => 1,
        BrushTool::Smooth => 2,
        BrushTool::Flatten => 3,
        other => return Err(format!("{other:?} dabs run on the CPU")),
    };
    jobs.require_dxc("a terrain dab")?;
    let [gx0, gz0, gx1, gz1] = dab.rect;
    if gx0 > gx1 || gz0 > gz1 {
        return Ok(Vec::new());
    }
    let (vx, vz) = dab.vertices;
    let (rx0, rz0) = (gx0.saturating_sub(1), gz0.saturating_sub(1));
    let (rx1, rz1) = ((gx1 + 1).min(vx - 1), (gz1 + 1).min(vz - 1));
    let read: Vec<u32> = (rz0..=rz1)
        .flat_map(|gz| (rx0..=rx1).map(move |gx| (gx, gz)))
        .map(|(gx, gz)| u32::from(height(gx, gz)))
        .collect();
    let (width, depth) = (gx1 - gx0 + 1, gz1 - gz0 + 1);
    let params: [u32; 24] = [
        gx0,
        gz0,
        width,
        depth,
        rx0,
        rz0,
        rx1 - rx0 + 1,
        rz1 - rz0 + 1,
        vx,
        vz,
        tool,
        0,
        dab.center.0.to_bits(),
        dab.center.1.to_bits(),
        dab.cell.to_bits(),
        dab.rate.to_bits(),
        RAISE_METERS.to_bits(),
        dab.samples_per_meter.to_bits(),
        dab.start_height.to_bits(),
        dab.brush.radius.to_bits(),
        dab.brush.hardness.to_bits(),
        0,
        0,
        0,
    ];
    let count = width * depth;
    let out = jobs.run_kernel(
        "terrain dab",
        &format!("{KERNEL_PRELUDE}{SOFT_F32}{DAB_WGSL}"),
        count,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&read)),
            Binding::Output(u64::from(count) * 4),
        ],
    )?;
    let values: &[u32] = bytemuck::cast_slice(&out[0]);
    Ok(values
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != u32::MAX)
        .map(|(i, &v)| {
            let i = i as u32;
            (gx0 + i % width, gz0 + i / width, v as u16)
        })
        .collect())
}

/// A dab on the tools' shared GPU, or on the CPU where it cannot run there (the reason
/// logged): the same heights either way.
pub fn height_dab_on(dab: &HeightDab, height: impl Fn(u32, u32) -> u16) -> Vec<(u32, u32, u16)> {
    let gpu = GpuJobs::shared().and_then(|shared| {
        let mut jobs = shared.lock().unwrap_or_else(|p| p.into_inner());
        height_dab_gpu(&mut jobs, dab, &height)
    });
    match gpu {
        Ok(updates) => updates,
        Err(reason) => {
            ackee_core::log::debug!(%reason, "a terrain dab on the CPU");
            height_dab(dab, height)
        }
    }
}
