//! The sky-exposure map's rays on the GPU (Phase 57d), byte-identical to the CPU's.
//!
//! The map is quantized to bytes and committed with a terrain, so the GPU's map must be the
//! CPU's to the byte. Every cell's rays are the CPU's: their start, and their directions from
//! the cell's seeded SplitMix64 stream and `cosine_hemisphere` (whose `sin` and `cos` no GPU
//! reproduces), are made on the worker pool and uploaded. One invocation then traces one ray
//! against the bake's BVH as [`Bvh::occluded`] does, deciding each comparison the walk turns
//! on -- does the ray enter this box, does it hit this triangle -- in one of two ways:
//!
//! - **In the GPU's own floats, where the answer is certain:** where the value compared is
//!   further from its threshold than any rounding difference between this GPU and the CPU
//!   could carry it, a margin of 1e-5 of the magnitudes the value was computed from (ten
//!   times the few parts in ten million they can differ by: GPU division is allowed 2.5 ulp,
//!   and drivers fuse multiplies and adds).
//! - **Exactly, where it is not:** the same slab test or Möller-Trumbore again in
//!   `ackee_gpu_jobs::SOFT_F32`'s exact arithmetic, the CPU's operations in the CPU's order,
//!   to the CPU's answer bit for bit. A ray grazing an edge or a box's face takes this path for
//!   that one test.
//!
//! Every decision is therefore the CPU's, and whether a ray is blocked does not depend on the
//! order the hierarchy is walked in, so the kernel walks it in plain stack order. The rays go
//! up in batches of about four million.

use ackee_asset::sky_exposure::SkyExposure;
use ackee_gpu_jobs::{
    Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, SOFT_F32, Task, ToolDevice,
};
use ackee_terrain::TileSource;

use crate::bvh::{Bvh, MIN_DISTANCE};
use crate::sky_exposure::{Cells, SkyExposureSettings, TerrainTarget, bake_over, quantized};

/// The most rays one batch traces: 48 MB of directions.
const MAX_BATCH_RAYS: usize = 1 << 22;

const TRACE_WGSL: &str = r#"
// The constants are the CPU's, as float bits: 1e-20 (a direction's smallest component),
// 1e-12 (a triangle's smallest determinant) and `bvh::MIN_DISTANCE`.
struct Params {
    rays: u32, max_distance: u32, nodes: u32, tiny: u32,
    det_epsilon: u32, min_distance: u32, p0: u32, p1: u32,
}
@group(0) @binding(1) var<uniform> params: Params;
// Per node: its box's min (float bits) and its first triangle or second child, then its max
// and its triangle count (0 for an inner node).
@group(0) @binding(2) var<storage, read> nodes: array<vec4<u32>>;
// Per triangle: its first corner and its two edges from it, as float bits.
@group(0) @binding(3) var<storage, read> triangles: array<u32>;
@group(0) @binding(4) var<storage, read> origins: array<u32>;
@group(0) @binding(5) var<storage, read> directions: array<u32>;
// 1 open, 0 blocked, 2 a hierarchy deeper than the stack (the CPU traces that cell).
@group(0) @binding(6) var<storage, read_write> open: array<u32>;

// How far from its threshold a value must be for a decision on it to be certain, as a
// fraction of the magnitudes it was computed from.
const CERTAIN: f32 = 1e-5;
// Absolute slack, past anything a flushed subnormal could change.
const FLOOR: f32 = 1e-30;
const NO: u32 = 0u;
const YES: u32 = 1u;
const UNSURE: u32 = 2u;
const ZERO: u32 = 0u;
const ONE: u32 = 0x3f800000u;

fn bits3(buffer: u32, i: u32) -> vec3<u32> {
    if (buffer == 0u) {
        return vec3<u32>(origins[i], origins[i + 1u], origins[i + 2u]);
    }
    return vec3<u32>(directions[i], directions[i + 1u], directions[i + 2u]);
}

fn corner(t: u32, k: u32) -> vec3<u32> {
    let i = 9u * t + 3u * k;
    return vec3<u32>(triangles[i], triangles[i + 1u], triangles[i + 2u]);
}

// ---- Exactly: the CPU's operations in `SOFT_F32` -------------------------------------------

// `Aabb::entry` reached, the slab test at `limit`.
fn entered_exactly(lo: vec3<u32>, hi: vec3<u32>, origin: vec3<u32>, inverse: vec3<u32>,
                   limit: u32) -> bool {
    let t1 = sv_mul(sv_sub(lo, origin), inverse);
    let t2 = sv_mul(sv_sub(hi, origin), inverse);
    let low = sv_min(t1, t2);
    let high = sv_max(t1, t2);
    let near = sf_max_num(sf_max(low.x, sf_max(low.y, low.z)), ZERO);
    let far = sf_min_num(sf_min(high.x, sf_min(high.y, high.z)), limit);
    return sf_le(near, far);
}

// `Triangle::intersect` hit within `limit`.
fn hits_exactly(t: u32, origin: vec3<u32>, direction: vec3<u32>, limit: u32) -> bool {
    let a = corner(t, 0u);
    let e1 = corner(t, 1u);
    let e2 = corner(t, 2u);
    let p = sv_cross(direction, e2);
    let det = sv_dot(e1, p);
    if (sf_lt(sf_abs(det), params.det_epsilon)) { return false; }
    let inverse = sf_div(ONE, det);
    let s = sv_sub(origin, a);
    let u = sf_mul(sv_dot(s, p), inverse);
    if (!(sf_le(ZERO, u) && sf_le(u, ONE))) { return false; }
    let q = sv_cross(s, e1);
    let v = sf_mul(sv_dot(direction, q), inverse);
    if (sf_lt(v, ZERO) || sf_gt(sf_add(u, v), ONE)) { return false; }
    let distance = sf_mul(sv_dot(e2, q), inverse);
    return sf_gt(distance, params.min_distance) && sf_lt(distance, limit);
}

// ---- In the GPU's floats, where certain ------------------------------------------------------

// Whether the CPU's slab test enters this box: each slab distance known to within its margin,
// so the nearest exit and the furthest entry are known to within an interval.
fn entered_surely(lo: vec3<f32>, hi: vec3<f32>, origin: vec3<f32>, inverse: vec3<f32>,
                  limit: f32) -> u32 {
    let t1 = (lo - origin) * inverse;
    let t2 = (hi - origin) * inverse;
    let low = min(t1, t2);
    let high = max(t1, t2);
    let dl = abs(low) * CERTAIN + FLOOR;
    let dh = abs(high) * CERTAIN + FLOOR;
    let near_lo = max(max(low.x - dl.x, max(low.y - dl.y, low.z - dl.z)), 0.0);
    let near_hi = max(max(low.x + dl.x, max(low.y + dl.y, low.z + dl.z)), 0.0);
    let far_lo = min(min(high.x - dh.x, min(high.y - dh.y, high.z - dh.z)), limit);
    let far_hi = min(min(high.x + dh.x, min(high.y + dh.y, high.z + dh.z)), limit);
    if (near_hi <= far_lo) { return YES; }
    if (near_lo > far_hi) { return NO; }
    return UNSURE;
}

// Each of a cross product's components bounded by the products it is made of.
fn cross_bound(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    let x = abs(a);
    let y = abs(b);
    return vec3<f32>(x.y * y.z + y.y * x.z, x.z * y.x + y.z * x.x, x.x * y.y + y.x * x.y);
}

// Whether the CPU's Möller-Trumbore hits this triangle within `limit`.
fn hits_surely(t: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> u32 {
    let a = bitcast<vec3<f32>>(corner(t, 0u));
    let e1 = bitcast<vec3<f32>>(corner(t, 1u));
    let e2 = bitcast<vec3<f32>>(corner(t, 2u));
    let p = cross(direction, e2);
    let bp = cross_bound(direction, e2);
    let det = dot(e1, p);
    let det_margin = CERTAIN * dot(abs(e1), bp) + FLOOR;
    let epsilon = bitcast<f32>(params.det_epsilon);
    if (abs(det) + det_margin < epsilon) { return NO; }
    // Where the determinant is not known to within an eighth, the quotients below are not
    // known to within their margins.
    if (abs(det) - det_margin < epsilon || abs(det) < det_margin * 8.0) { return UNSURE; }
    let inverse = 1.0 / det;
    // How much the inverse's error grows each quotient by, relatively.
    let spread = det_margin / abs(det);
    let s = origin - a;
    let u_num = dot(s, p);
    let u = u_num * inverse;
    let u_margin = (CERTAIN * dot(abs(s), bp) + abs(u_num) * spread) / abs(det) + FLOOR;
    let q = cross(s, e1);
    let bq = cross_bound(s, e1);
    let v_num = dot(direction, q);
    let v = v_num * inverse;
    let v_margin = (CERTAIN * dot(abs(direction), bq) + abs(v_num) * spread) / abs(det) + FLOOR;
    let t_num = dot(e2, q);
    let distance = t_num * inverse;
    let t_margin = (CERTAIN * dot(abs(e2), bq) + abs(t_num) * spread) / abs(det) + FLOOR;
    let w = u + v;
    let w_margin = u_margin + v_margin + abs(w) * CERTAIN;
    let min_distance = bitcast<f32>(params.min_distance);
    // A test that certainly fails is a miss, whatever the others.
    if (u + u_margin < 0.0 || u - u_margin > 1.0 || v + v_margin < 0.0 || w - w_margin > 1.0
        || distance + t_margin <= min_distance || distance - t_margin >= limit) {
        return NO;
    }
    if (u - u_margin >= 0.0 && u + u_margin <= 1.0 && v - v_margin >= 0.0
        && w + w_margin <= 1.0 && distance - t_margin > min_distance
        && distance + t_margin < limit) {
        return YES;
    }
    return UNSURE;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let ray = slice.offset + id.x;
    if (ray >= slice.count) { return; }
    let origin = bits3(0u, 3u * (ray / params.rays));
    let direction = bits3(1u, 3u * ray);
    if (params.nodes == 0u) { open[ray] = 1u; return; }
    // `Vec3::select(direction.abs().cmplt(tiny.abs()), tiny, direction).recip()`, with `tiny`
    // 1e-20 carrying the direction's signs: exactly, and in the GPU's floats.
    var inverse: vec3<u32>;
    var inverse_f: vec3<f32>;
    for (var c = 0u; c < 3u; c++) {
        let tiny = params.tiny | (direction[c] & SF_SIGN);
        var d = direction[c];
        if (sf_lt(sf_abs(direction[c]), sf_abs(tiny))) { d = tiny; }
        inverse[c] = sf_div(ONE, d);
        inverse_f[c] = 1.0 / bitcast<f32>(d);
    }
    let origin_f = bitcast<vec3<f32>>(origin);
    let direction_f = bitcast<vec3<f32>>(direction);
    let limit = params.max_distance;
    let limit_f = bitcast<f32>(limit);
    var stack: array<u32, 64>;
    stack[0] = 0u;
    var top = 1u;
    while (top > 0u) {
        top = top - 1u;
        let index = stack[top];
        let low = nodes[2u * index];
        let high = nodes[2u * index + 1u];
        var entry = entered_surely(bitcast<vec3<f32>>(low.xyz), bitcast<vec3<f32>>(high.xyz),
                                   origin_f, inverse_f, limit_f);
        if (entry == UNSURE) {
            entry = select(NO, YES, entered_exactly(low.xyz, high.xyz, origin, inverse, limit));
        }
        if (entry == NO) { continue; }
        if (high.w > 0u) {
            for (var t = low.w; t < low.w + high.w; t++) {
                var hit = hits_surely(t, origin_f, direction_f, limit_f);
                if (hit == UNSURE) {
                    hit = select(NO, YES, hits_exactly(t, origin, direction, limit));
                }
                if (hit == YES) { open[ray] = 0u; return; }
            }
            continue;
        }
        if (top + 2u > 64u) { open[ray] = 2u; return; }
        stack[top] = low.w;
        stack[top + 1u] = index + 1u;
        top = top + 2u;
    }
    open[ray] = 1u;
}
"#;

/// The BVH as the kernel reads it: its nodes, and each triangle's first corner and two edges
/// (computed here as `Triangle::intersect` computes them, the same bits).
fn upload_bvh(bvh: &Bvh) -> (Vec<u32>, Vec<u32>) {
    let nodes = bvh.gpu_nodes();
    let triangles = bvh
        .triangles()
        .iter()
        .flat_map(|t| {
            let (e1, e2) = (t.b - t.a, t.c - t.a);
            [t.a, e1, e2]
                .into_iter()
                .flat_map(|v| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()])
        })
        .collect();
    (nodes, triangles)
}

/// [`bake_over`] with every ray traced on a GPU the caller holds: the same map to the byte. A
/// ray the kernel could not trace (a hierarchy deeper than its stack) sends its cell to the
/// CPU.
pub fn bake_over_gpu<S: TileSource + ?Sized>(
    jobs: &mut GpuJobs,
    occluders: &Bvh,
    terrain: &TerrainTarget<'_, S>,
    settings: &SkyExposureSettings,
) -> Result<SkyExposure, String> {
    jobs.require_dxc("the sky-exposure bake")?;
    let cells = Cells::of(terrain, settings);
    let rays = settings.rays.max(1);
    let (mut nodes, mut triangles) = upload_bvh(occluders);
    let node_count = (nodes.len() / 8) as u32;
    // Never empty: a kernel's arrays have a first element.
    nodes.resize(nodes.len().max(8), 0);
    triangles.resize(triangles.len().max(9), 0);
    let node_buffer = jobs.upload("the BVH's nodes", bytemuck::cast_slice(&nodes))?;
    let triangle_buffer = jobs.upload("the BVH's triangles", bytemuck::cast_slice(&triangles))?;
    let params = [
        rays,
        settings.max_distance.to_bits(),
        node_count,
        1e-20f32.to_bits(),
        1e-12f32.to_bits(),
        MIN_DISTANCE.to_bits(),
        0,
        0,
    ];
    let mut exposure = vec![u8::MAX; cells.ground.len()];
    let traced: Vec<usize> = (0..cells.ground.len())
        .filter(|&i| cells.ground[i].is_some())
        .collect();
    let per_batch = (MAX_BATCH_RAYS / rays as usize).max(1);
    for batch in traced.chunks(per_batch) {
        // The batch's rays, made on the pool as the CPU makes them.
        let made = ackee_core::tasks::par_map(batch.to_vec(), |index| {
            let mut origin = [0u32; 3];
            let mut directions = Vec::with_capacity(rays as usize * 3);
            cells.for_each_ray(index, settings, |from, direction| {
                origin = [from.x.to_bits(), from.y.to_bits(), from.z.to_bits()];
                directions.extend([
                    direction.x.to_bits(),
                    direction.y.to_bits(),
                    direction.z.to_bits(),
                ]);
            });
            (origin, directions)
        });
        let origins: Vec<u32> = made.iter().flat_map(|(o, _)| *o).collect();
        let directions: Vec<u32> = made.iter().flat_map(|(_, d)| d.iter().copied()).collect();
        let count = (batch.len() * rays as usize) as u32;
        let out = jobs.run_kernel(
            "sky exposure",
            &format!("{KERNEL_PRELUDE}{SOFT_F32}{TRACE_WGSL}"),
            count,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Resident(&node_buffer),
                Binding::Resident(&triangle_buffer),
                Binding::Read(bytemuck::cast_slice(&origins)),
                Binding::Read(bytemuck::cast_slice(&directions)),
                Binding::Output(u64::from(count) * 4),
            ],
        )?;
        let open: &[u32] = bytemuck::cast_slice(&out[0]);
        for (k, &index) in batch.iter().enumerate() {
            let flags = &open[k * rays as usize..(k + 1) * rays as usize];
            exposure[index] = match flags.iter().any(|&f| f > 1) {
                // The kernel's stack ran out: this cell's rays on the CPU.
                true => {
                    let mut count = 0u32;
                    cells.for_each_ray(index, settings, |from, direction| {
                        if !occluders.occluded(from, direction, settings.max_distance) {
                            count += 1;
                        }
                    });
                    quantized(count, rays)
                }
                false => quantized(flags.iter().sum(), rays),
            };
        }
    }
    Ok(cells.finish(exposure, settings))
}

/// [`bake_over`] on the device asked for (Phase 57d): the GPU's map is the CPU's to the byte
/// ([`Equivalence::Identical`]), so `auto` takes it where there is a GPU; `verify` bakes on
/// both and fails on any byte of difference.
pub fn bake_over_on<S: TileSource + ?Sized>(
    occluders: &Bvh,
    terrain: &TerrainTarget<'_, S>,
    settings: &SkyExposureSettings,
    device: ToolDevice,
    verify: bool,
) -> Result<(SkyExposure, Ran), String> {
    let compare = |a: &SkyExposure, b: &SkyExposure| {
        ackee_gpu_jobs::identical(&a.exposure, &b.exposure)?;
        ackee_gpu_jobs::identical(&a.puddle, &b.puddle)
    };
    let task = Task {
        name: "sky exposure",
        equivalence: Equivalence::Identical,
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| bake_over_gpu(jobs, occluders, terrain, settings),
        || bake_over(occluders, terrain, settings),
    )
}
