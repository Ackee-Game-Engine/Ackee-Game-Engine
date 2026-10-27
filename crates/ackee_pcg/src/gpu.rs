//! The point-wise nodes on the GPU (Phase 79b), through Phase 57's tool jobs.
//!
//! A grid's points, noise, thinning and transforms are the same operation on every point, so a
//! batch of cells runs each such node as one kernel over all their points. Every kernel does
//! the CPU's operations ([`crate::random`], [`crate::eval`]) in the CPU's order: the hashes in
//! 32-bit integers, which every GPU does as the CPU does, and the floats in
//! `ackee_gpu_jobs::SOFT_F32`'s exact arithmetic, since a GPU's own floats are not the CPU's (a
//! driver fuses a multiply and an add, WGSL's division is allowed 2.5 ulp). So the GPU gives
//! the CPU's bytes ([`ackee_gpu_jobs::Equivalence::Identical`]), `auto` takes it, and
//! `--verify` holds it to the CPU byte for byte.
//!
//! The rest of a graph (Poisson-disk sampling, splines, meshes, pruning, copies, spawns) stays
//! on the CPU, between the kernels.

use ackee_gpu_jobs::{Binding, GpuJobs, KERNEL_PRELUDE, SOFT_F32};

use crate::eval::TransformParams;
use crate::points::Point;
use crate::random::GRADIENTS;

/// Hashes, draws and noise, as [`crate::random`] has them.
fn common() -> String {
    let bits = |v: f32| format!("{}u", v.to_bits());
    let gradients: Vec<String> = GRADIENTS
        .iter()
        .map(|(x, y)| format!("vec2<u32>({}, {})", bits(*x), bits(*y)))
        .collect();
    format!(
        r#"
const P_ONE: u32 = {one};
const P_HALF: u32 = {half};
const P_TWO: u32 = {two};
const P_SIX: u32 = {six};
const P_FIFTEEN: u32 = {fifteen};
const P_TEN: u32 = {ten};
const P_SQRT2: u32 = {sqrt2};
const P_TAU: u32 = {tau};
const P_UNIT: u32 = {unit};
const P_ZERO: u32 = 0u;
var<private> GRADIENTS: array<vec2<u32>, 16> = array<vec2<u32>, 16>({gradients});

fn mix32(h0: u32) -> u32 {{
    var h = h0;
    h = h ^ (h >> 16u);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15u);
    h = h * 0x846ca68bu;
    return h ^ (h >> 16u);
}}

fn combine(a: u32, b: u32) -> u32 {{
    return mix32(a ^ (mix32(b) + 0x9e3779b9u));
}}

fn key_of(salt: u32, seed: u32, index: u32) -> vec2<u32> {{
    let lo = combine(combine(seed, salt), index);
    let hi = combine(lo, salt ^ 0x68e31da4u);
    return vec2<u32>(lo, hi);
}}

fn draw(key: vec2<u32>, seed: u32, salt: u32, n: u32) -> u32 {{
    let h = combine(combine(key.x, key.y ^ combine(seed, salt)), n * 0x27d4eb2du);
    return sf_mul(sf_from_u32(h >> 8u), P_UNIT);
}}

fn fade(t: u32) -> u32 {{
    let t3 = sf_mul(sf_mul(t, t), t);
    let inner = sf_add(sf_mul(t, sf_sub(sf_mul(t, P_SIX), P_FIFTEEN)), P_TEN);
    return sf_mul(t3, inner);
}}

fn pdot(cx: i32, cy: i32, dx: u32, dy: u32, seed: u32) -> u32 {{
    let g = GRADIENTS[combine(combine(seed, bitcast<u32>(cx)), bitcast<u32>(cy)) & 15u];
    return sf_add(sf_mul(g.x, dx), sf_mul(g.y, dy));
}}

fn perlin(x: u32, y: u32, seed: u32) -> u32 {{
    let x0 = sf_floor(x);
    let y0 = sf_floor(y);
    let fx = sf_sub(x, x0);
    let fy = sf_sub(y, y0);
    let ix = sf_to_i32(x0);
    let iy = sf_to_i32(y0);
    let n00 = pdot(ix, iy, fx, fy, seed);
    let n10 = pdot(ix + 1, iy, sf_sub(fx, P_ONE), fy, seed);
    let n01 = pdot(ix, iy + 1, fx, sf_sub(fy, P_ONE), seed);
    let n11 = pdot(ix + 1, iy + 1, sf_sub(fx, P_ONE), sf_sub(fy, P_ONE), seed);
    let u = fade(fx);
    let v = fade(fy);
    let top = sf_add(n00, sf_mul(sf_sub(n10, n00), u));
    let bottom = sf_add(n01, sf_mul(sf_sub(n11, n01), u));
    return sf_mul(sf_add(top, sf_mul(sf_sub(bottom, top), v)), P_SQRT2);
}}

fn clamp01(v: u32) -> u32 {{
    var out = v;
    if (sf_lt(out, P_ZERO)) {{ out = P_ZERO; }}
    if (sf_gt(out, P_ONE)) {{ out = P_ONE; }}
    return out;
}}
"#,
        one = bits(1.0),
        half = bits(0.5),
        two = bits(2.0),
        six = bits(6.0),
        fifteen = bits(15.0),
        ten = bits(10.0),
        sqrt2 = bits(std::f32::consts::SQRT_2),
        tau = bits(std::f32::consts::TAU),
        unit = bits(1.0 / 16_777_216.0),
        gradients = gradients.join(", "),
    )
}

fn source(body: &str) -> String {
    format!("{KERNEL_PRELUDE}{SOFT_F32}{}{body}", common())
}

const GRID: &str = r#"
struct Params { a: vec4<u32>, b: vec4<u32> }
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> cells: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let item = slice.offset + id.x;
    if (item >= slice.count) { return; }
    let n = params.a.x;
    let size = params.a.y;
    let step = params.a.z;
    let jitter = params.a.w;
    let seed = params.b.x;
    let salt = params.b.y;
    let per = n * n;
    let c = item / per;
    let local = item % per;
    let i = local % n;
    let j = local / n;
    let cx = bitcast<i32>(cells[c * 3u]);
    let cz = bitcast<i32>(cells[c * 3u + 1u]);
    let cs = cells[c * 3u + 2u];
    let key = key_of(salt, cs, local);
    let d0 = draw(key, seed, salt, 0u);
    let d1 = draw(key, seed, salt, 1u);
    let ox = sf_mul(sf_from_i32(cx), size);
    let oz = sf_mul(sf_from_i32(cz), size);
    let x = sf_add(ox, sf_mul(sf_add(sf_add(sf_from_u32(i), P_HALF), sf_mul(sf_sub(d0, P_HALF), jitter)), step));
    let z = sf_add(oz, sf_mul(sf_add(sf_add(sf_from_u32(j), P_HALF), sf_mul(sf_sub(d1, P_HALF), jitter)), step));
    out[item * 4u] = x;
    out[item * 4u + 1u] = z;
    out[item * 4u + 2u] = key.x;
    out[item * 4u + 3u] = key.y;
}
"#;

const NOISE: &str = r#"
struct Params { a: vec4<u32> }
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> points: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let item = slice.offset + id.x;
    if (item >= slice.count) { return; }
    let scale = params.a.x;
    let octaves = params.a.y;
    let seed = params.a.z;
    let px = sf_div(points[item * 2u], scale);
    let pz = sf_div(points[item * 2u + 1u], scale);
    var sum = P_ZERO;
    var amplitude = P_ONE;
    var total = P_ZERO;
    var frequency = P_ONE;
    for (var octave = 0u; octave < octaves; octave = octave + 1u) {
        let n = perlin(sf_mul(px, frequency), sf_mul(pz, frequency), seed + octave * 7919u);
        sum = sf_add(sum, sf_mul(n, amplitude));
        total = sf_add(total, amplitude);
        amplitude = sf_mul(amplitude, P_HALF);
        frequency = sf_mul(frequency, P_TWO);
    }
    out[item] = clamp01(sf_add(sf_mul(sf_div(sum, total), P_HALF), P_HALF));
}
"#;

const THIN: &str = r#"
struct Params { a: vec4<u32> }
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> points: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let item = slice.offset + id.x;
    if (item >= slice.count) { return; }
    let key = vec2<u32>(points[item * 3u], points[item * 3u + 1u]);
    let density = points[item * 3u + 2u];
    out[item] = select(0u, 1u, sf_lt(draw(key, params.a.x, params.a.y, 0u), density));
}
"#;

const TRANSFORM: &str = r#"
struct Params { a: vec4<u32>, b: vec4<u32>, c: vec4<u32>, d: vec4<u32> }
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> points: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let item = slice.offset + id.x;
    if (item >= slice.count) { return; }
    let seed = params.a.x;
    let salt = params.a.y;
    let yaw0 = params.a.z;
    let yaw1 = params.a.w;
    let scale0 = params.b.x;
    let scale1 = params.b.y;
    let tilt = params.b.z;
    let offset = vec3<u32>(params.b.w, params.c.x, params.c.y);
    let jitter = vec3<u32>(params.c.z, params.c.w, params.d.x);
    let at = item * 9u;
    let key = vec2<u32>(points[at + 7u], points[at + 8u]);
    var position = vec3<u32>(points[at], points[at + 1u], points[at + 2u]);
    var yaw = points[at + 3u];
    var scale = points[at + 4u];
    var tilted = points[at + 5u];
    var lean = points[at + 6u];
    yaw = sf_add(yaw, sf_add(yaw0, sf_mul(sf_sub(yaw1, yaw0), draw(key, seed, salt, 0u))));
    scale = sf_mul(scale, sf_add(scale0, sf_mul(sf_sub(scale1, scale0), draw(key, seed, salt, 1u))));
    if (sf_gt(tilt, P_ZERO)) {
        tilted = sf_mul(tilt, draw(key, seed, salt, 2u));
        lean = sf_mul(P_TAU, draw(key, seed, salt, 3u));
    }
    for (var a = 0u; a < 3u; a = a + 1u) {
        let moved = sf_add(position[a], offset[a]);
        let d = sf_sub(sf_mul(draw(key, seed, salt, 4u + a), P_TWO), P_ONE);
        position[a] = sf_add(moved, sf_mul(d, jitter[a]));
    }
    let o = item * 7u;
    out[o] = position.x;
    out[o + 1u] = position.y;
    out[o + 2u] = position.z;
    out[o + 3u] = yaw;
    out[o + 4u] = scale;
    out[o + 5u] = tilted;
    out[o + 6u] = lean;
}
"#;

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

fn count(n: usize, what: &str) -> Result<u32, String> {
    u32::try_from(n).map_err(|_| format!("{what}: {n} points is more than one job holds"))
}

/// Every cell's grid points before the ground, `(x, z, key)`, cell after cell.
#[allow(clippy::too_many_arguments)]
pub(crate) fn grid(
    jobs: &mut GpuJobs,
    cells: &[(i32, i32)],
    cell_seeds: &[u32],
    size: f32,
    n: u32,
    jitter: f32,
    seed: u32,
    salt: u32,
) -> Result<Vec<(f32, f32, u64)>, String> {
    let total = count(cells.len() * (n * n) as usize, "a grid")?;
    let step = size / n as f32;
    let params: [u32; 8] = [
        n,
        size.to_bits(),
        step.to_bits(),
        jitter.to_bits(),
        seed,
        salt,
        0,
        0,
    ];
    let table: Vec<u32> = cells
        .iter()
        .zip(cell_seeds)
        .flat_map(|(&(x, z), &s)| [x as u32, z as u32, s])
        .collect();
    let out = jobs.run_kernel(
        "pcg grid",
        &source(GRID),
        total,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&table)),
            Binding::Output(u64::from(total) * 16),
        ],
    )?;
    Ok(words(&out[0])
        .as_chunks::<4>()
        .0
        .iter()
        .take(total as usize)
        .map(|w| {
            (
                f32::from_bits(w[0]),
                f32::from_bits(w[1]),
                (u64::from(w[3]) << 32) | u64::from(w[2]),
            )
        })
        .collect())
}

/// Fractal noise at points `(x, z)`.
pub(crate) fn noise(
    jobs: &mut GpuJobs,
    xz: &[[f32; 2]],
    scale: f32,
    octaves: u32,
    seed: u32,
) -> Result<Vec<f32>, String> {
    let total = count(xz.len(), "noise")?;
    let params: [u32; 4] = [scale.to_bits(), octaves.clamp(1, 8), seed, 0];
    let input: Vec<u32> = xz
        .iter()
        .flat_map(|p| [p[0].to_bits(), p[1].to_bits()])
        .collect();
    let out = jobs.run_kernel(
        "pcg noise",
        &noise_kernel(),
        total,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&input)),
            Binding::Output(u64::from(total) * 4),
        ],
    )?;
    Ok(words(&out[0])
        .into_iter()
        .take(total as usize)
        .map(f32::from_bits)
        .collect())
}

/// Which points a thinning keeps: `(key, density)` each.
pub(crate) fn thin(
    jobs: &mut GpuJobs,
    points: &[(u64, f32)],
    seed: u32,
    salt: u32,
) -> Result<Vec<bool>, String> {
    let total = count(points.len(), "thinning")?;
    let params: [u32; 4] = [seed, salt, 0, 0];
    let input: Vec<u32> = points
        .iter()
        .flat_map(|&(k, d)| [k as u32, (k >> 32) as u32, d.to_bits()])
        .collect();
    let out = jobs.run_kernel(
        "pcg thin",
        &source(THIN),
        total,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&input)),
            Binding::Output(u64::from(total) * 4),
        ],
    )?;
    Ok(words(&out[0])
        .into_iter()
        .take(total as usize)
        .map(|w| w != 0)
        .collect())
}

/// Points moved by a transform node.
pub(crate) fn transform(
    jobs: &mut GpuJobs,
    points: &[Point],
    params: &TransformParams,
) -> Result<Vec<Point>, String> {
    let total = count(points.len(), "a transform")?;
    let p = params;
    let uniform: [u32; 16] = [
        p.seed,
        p.salt,
        p.yaw.0.to_bits(),
        p.yaw.1.to_bits(),
        p.scale.0.to_bits(),
        p.scale.1.to_bits(),
        p.tilt.to_bits(),
        p.offset[0].to_bits(),
        p.offset[1].to_bits(),
        p.offset[2].to_bits(),
        p.jitter[0].to_bits(),
        p.jitter[1].to_bits(),
        p.jitter[2].to_bits(),
        0,
        0,
        0,
    ];
    let input: Vec<u32> = points
        .iter()
        .flat_map(|q| {
            [
                q.position[0].to_bits(),
                q.position[1].to_bits(),
                q.position[2].to_bits(),
                q.yaw.to_bits(),
                q.scale.to_bits(),
                q.tilt.to_bits(),
                q.lean.to_bits(),
                q.key as u32,
                (q.key >> 32) as u32,
            ]
        })
        .collect();
    let out = jobs.run_kernel(
        "pcg transform",
        &source(TRANSFORM),
        total,
        &[
            Binding::Uniform(bytemuck::cast_slice(&uniform)),
            Binding::Read(bytemuck::cast_slice(&input)),
            Binding::Output(u64::from(total) * 28),
        ],
    )?;
    Ok(words(&out[0])
        .as_chunks::<7>()
        .0
        .iter()
        .zip(points)
        .map(|(w, q)| Point {
            position: [
                f32::from_bits(w[0]),
                f32::from_bits(w[1]),
                f32::from_bits(w[2]),
            ],
            yaw: f32::from_bits(w[3]),
            scale: f32::from_bits(w[4]),
            tilt: f32::from_bits(w[5]),
            lean: f32::from_bits(w[6]),
            ..*q
        })
        .collect())
}

/// For the tests: breaks the noise kernel (its last octave's amplitude halved twice), so a test
/// sees `--verify` fail on a shader that is wrong by a little.
#[doc(hidden)]
pub static BREAK_NOISE_FOR_TEST: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn noise_kernel() -> String {
    let source = source(NOISE);
    match BREAK_NOISE_FOR_TEST.load(std::sync::atomic::Ordering::SeqCst) {
        true => source.replace(
            "amplitude = sf_mul(amplitude, P_HALF);",
            "amplitude = sf_mul(sf_mul(amplitude, P_HALF), P_HALF);",
        ),
        false => source,
    }
}
