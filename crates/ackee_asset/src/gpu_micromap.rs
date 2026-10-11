//! Opacity micromaps baked with the GPU (Phase 57g), byte-identical to the CPU's bake.
//!
//! The bake's heavy part is looking at texels: for every micro-triangle, the range of alpha a
//! sample anywhere on it could blend, cell by cell of the texture it covers. That part is
//! integer geometry on 16.16 fixed-point corners (half-plane tests by the signs of cross
//! products, texel lookups that wrap), so the GPU does it to the same answer by
//! construction: one invocation a micro-triangle, its products taken in 64 bits from 32-bit
//! halves as the CPU takes them in 128. Everything with a float in it stays on the CPU, which
//! [`bake_with_ranges`] arranges: the lattice's fixed-point positions (from UVs in double
//! precision), each micro-triangle's state from its range, and which way an unknown one leans
//! (a bilinear sample). A lattice too far out for 32-bit corners is the CPU's.

use ackee_geometry::micromap::{
    AlphaPlane, BakeInput, BakeSettings, MicroRanges, OpacityMicromap, RangeRequest, bake,
    bake_with_ranges,
};
use ackee_gpu_jobs::{Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, Task, ToolDevice};

/// The largest fixed-point coordinate sent to the GPU: cross products of differences of these
/// stay inside 64 bits taken as two 32-bit halves, and a cell's corner inside 32.
const LARGEST_FIXED: i64 = 1 << 29;

/// The most micro-triangles one job looks at.
const MAX_BATCH_ITEMS: usize = 1 << 22;

const RANGE_WGSL: &str = r#"
struct Params { width: i32, height: i32, whole: u32, p0: u32 }
@group(0) @binding(1) var<uniform> params: Params;
// Per request: its level, where its lattice starts and where its micro-triangles start.
@group(0) @binding(2) var<storage, read> requests: array<vec4<u32>>;
// Per micro-triangle: its request.
@group(0) @binding(3) var<storage, read> owner: array<u32>;
@group(0) @binding(4) var<storage, read> lattice: array<vec2<i32>>;
@group(0) @binding(5) var<storage, read> alpha: array<u32>;
// Per micro-triangle: the lowest alpha, the highest, and whether a cell touched it.
@group(0) @binding(6) var<storage, read_write> out: array<u32>;

const FIXED_SHIFT: u32 = 16u;
const FIXED: i32 = 65536;
const MARGIN: i32 = 256;
const MAX_CELLS: i32 = 65536;

// `micro_triangle`: the bird curve's micro-triangle `index` of `level`, as its corners'
// lattice coordinates.
fn even_bits(value: u32) -> u32 {
    var x = value & 0x55555555u;
    x = (x | (x >> 1u)) & 0x33333333u;
    x = (x | (x >> 2u)) & 0x0f0f0f0fu;
    x = (x | (x >> 4u)) & 0x00ff00ffu;
    x = (x | (x >> 8u)) & 0x0000ffffu;
    return x;
}

fn prefix_xor(value: u32) -> u32 {
    var x = value;
    x = x ^ ((x >> 1u) & 0x7fff7fffu);
    x = x ^ ((x >> 2u) & 0x3fff3fffu);
    x = x ^ ((x >> 4u) & 0x0fff0fffu);
    x = x ^ ((x >> 8u) & 0x00ff00ffu);
    return x;
}

fn micro_corners(index: u32, level: u32) -> array<vec2<u32>, 3> {
    if (level == 0u) {
        return array<vec2<u32>, 3>(vec2<u32>(0u, 0u), vec2<u32>(1u, 0u), vec2<u32>(0u, 1u));
    }
    let b0 = even_bits(index);
    let b1 = even_bits(index >> 1u);
    let fx = prefix_xor(b0);
    let fy = prefix_xor(b0 & ~b1);
    let t = fy ^ b1;
    let mask = (1u << level) - 1u;
    let u = ((fx & ~t) | (b0 & ~t) | (~b0 & ~fx & t)) & mask;
    let v = (fy ^ b0) & mask;
    let w = ((~fx & ~t) | (b0 & ~t) | (~b0 & fx & t)) & mask;
    if (((u ^ v ^ w) & 1u) == 1u) {
        return array<vec2<u32>, 3>(vec2<u32>(u, v), vec2<u32>(u + 1u, v), vec2<u32>(u, v + 1u));
    }
    // Inverted: named by the lattice point its corners step back from.
    let a = u + 1u;
    let b = v + 1u;
    return array<vec2<u32>, 3>(vec2<u32>(a, b), vec2<u32>(a - 1u, b), vec2<u32>(a, b - 1u));
}

fn lattice_index(a: u32, b: u32, n: u32) -> u32 {
    var before = 0u;
    if (b > 0u) { before = b * (n + 1u) - (b * (b - 1u)) / 2u; }
    return before + a;
}

// 64-bit products from 32-bit halves: (high word, low word), two's complement.
fn mul_wide(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xffffu;
    let a1 = a >> 16u;
    let b0 = b & 0xffffu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 16u) + (p01 & 0xffffu) + (p10 & 0xffffu);
    return vec2<u32>(p11 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u),
                     (p00 & 0xffffu) | (mid << 16u));
}

fn negate64(x: vec2<u32>) -> vec2<u32> {
    let low = ~x.y + 1u;
    return vec2<u32>(~x.x + select(0u, 1u, low == 0u), low);
}

fn mul_signed(a: i32, b: i32) -> vec2<u32> {
    let product = mul_wide(u32(abs(a)), u32(abs(b)));
    if ((a < 0) != (b < 0)) { return negate64(product); }
    return product;
}

// The sign of `x - y`, both 64-bit two's complement.
fn compare64(x: vec2<u32>, y: vec2<u32>) -> i32 {
    let xh = bitcast<i32>(x.x);
    let yh = bitcast<i32>(y.x);
    if (xh != yh) { return select(-1, 1, xh > yh); }
    if (x.y != y.y) { return select(-1, 1, x.y > y.y); }
    return 0;
}

// The sign of `(b - a) x (p - a)`: positive where `p` is to the left of `a -> b`.
fn cross_sign(a: vec2<i32>, b: vec2<i32>, p: vec2<i32>) -> i32 {
    return compare64(mul_signed(b.x - a.x, p.y - a.y), mul_signed(b.y - a.y, p.x - a.x));
}

fn texel(x: i32, y: i32) -> u32 {
    let w = params.width;
    let h = params.height;
    let wx = ((x % w) + w) % w;
    let wy = ((y % h) + h) % h;
    return alpha[u32(wy * w + wx)];
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let item = slice.offset + id.x;
    if (item >= slice.count) { return; }
    let request = requests[owner[item]];
    let level = request.x;
    let n = 1u << level;
    let local = item - request.z;
    let corners = micro_corners(local, level);
    var c: array<vec2<i32>, 3>;
    for (var k = 0u; k < 3u; k++) {
        c[k] = lattice[request.y + lattice_index(corners[k].x, corners[k].y, n)];
    }
    let min_x = min(c[0].x, min(c[1].x, c[2].x)) - MARGIN;
    let max_x = max(c[0].x, max(c[1].x, c[2].x)) + MARGIN;
    let min_y = min(c[0].y, min(c[1].y, c[2].y)) - MARGIN;
    let max_y = max(c[0].y, max(c[1].y, c[2].y)) + MARGIN;
    let x0 = min_x >> FIXED_SHIFT;
    let x1 = max_x >> FIXED_SHIFT;
    let y0 = min_y >> FIXED_SHIFT;
    let y1 = max_y >> FIXED_SHIFT;
    let columns = x1 - x0 + 1;
    let rows = y1 - y0 + 1;
    // Past a whole period in both directions, or too many cells: every texel is in reach.
    if ((columns > params.width && rows > params.height) || columns > MAX_CELLS / rows) {
        out[item] = params.whole | (1u << 16u);
        return;
    }
    // Edges as half-planes facing the inside.
    let area = cross_sign(c[0], c[1], c[2]);
    var low = 255u;
    var high = 0u;
    var touched = false;
    for (var cy = y0; cy <= y1; cy++) {
        for (var cx = x0; cx <= x1; cx++) {
            let lo = vec2<i32>(cx * FIXED - MARGIN, cy * FIXED - MARGIN);
            let hi = vec2<i32>((cx + 1) * FIXED + MARGIN, (cy + 1) * FIXED + MARGIN);
            let cell = array<vec2<i32>, 4>(lo, vec2<i32>(hi.x, lo.y), hi, vec2<i32>(lo.x, hi.y));
            var apart = false;
            if (area != 0) {
                for (var e = 0u; e < 3u; e++) {
                    var a = c[e];
                    var b = c[(e + 1u) % 3u];
                    if (area < 0) {
                        let swap = a;
                        a = b;
                        b = swap;
                    }
                    var outside = true;
                    for (var k = 0u; k < 4u; k++) {
                        if (cross_sign(a, b, cell[k]) >= 0) { outside = false; }
                    }
                    if (outside) { apart = true; }
                }
            }
            if (apart) { continue; }
            touched = true;
            for (var k = 0u; k < 4u; k++) {
                let value = texel(cx + i32(k & 1u), cy + i32(k >> 1u));
                low = min(low, value);
                high = max(high, value);
            }
        }
    }
    out[item] = low | (high << 8u) | (select(0u, 1u, touched) << 16u);
}
"#;

/// The alpha ranges `requests` ask for, from the GPU: `None` for a request whose lattice is
/// too far out for the kernel's 32-bit corners (the CPU computes it).
fn gpu_ranges(
    jobs: &mut GpuJobs,
    plane: &AlphaPlane,
    requests: &[RangeRequest],
) -> Result<Vec<Option<MicroRanges>>, String> {
    let whole = plane
        .alpha
        .iter()
        .fold((u8::MAX, u8::MIN), |(lo, hi), &a| (lo.min(a), hi.max(a)));
    let params = [
        plane.width,
        plane.height,
        u32::from(whole.0) | (u32::from(whole.1) << 8),
        0,
    ];
    let alpha: Vec<u32> = plane.alpha.iter().map(|&a| u32::from(a)).collect();
    let alpha_buffer = jobs.upload("an alpha plane", bytemuck::cast_slice(&alpha))?;
    let fits = |request: &RangeRequest| {
        request
            .lattice
            .iter()
            .all(|p| p[0].abs() < LARGEST_FIXED && p[1].abs() < LARGEST_FIXED)
    };
    let mut answers: Vec<Option<MicroRanges>> = vec![None; requests.len()];
    let sent: Vec<usize> = (0..requests.len())
        .filter(|&r| fits(&requests[r]))
        .collect();
    let mut start = 0;
    while start < sent.len() {
        // Requests in batches of at most `MAX_BATCH_ITEMS` micro-triangles (one at least).
        let mut end = start;
        let mut items = 0usize;
        while end < sent.len() {
            let count = 1usize << (2 * requests[sent[end]].level);
            if end > start && items + count > MAX_BATCH_ITEMS {
                break;
            }
            items += count;
            end += 1;
        }
        let mut table = Vec::with_capacity(end - start);
        let mut owner = Vec::with_capacity(items);
        let mut lattice: Vec<[i32; 2]> = Vec::new();
        let mut first_item = 0u32;
        for (j, &r) in sent[start..end].iter().enumerate() {
            let request = &requests[r];
            let count = 1u32 << (2 * request.level);
            table.push([request.level, lattice.len() as u32, first_item, 0]);
            owner.extend(std::iter::repeat_n(j as u32, count as usize));
            lattice.extend(request.lattice.iter().map(|p| [p[0] as i32, p[1] as i32]));
            first_item += count;
        }
        let out = jobs.run_kernel(
            "micromap alpha ranges",
            &format!("{KERNEL_PRELUDE}{RANGE_WGSL}"),
            items as u32,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Read(bytemuck::cast_slice(&table)),
                Binding::Read(bytemuck::cast_slice(&owner)),
                Binding::Read(bytemuck::cast_slice(&lattice)),
                Binding::Resident(&alpha_buffer),
                Binding::Output(items as u64 * 4),
            ],
        )?;
        let words: &[u32] = bytemuck::cast_slice(&out[0]);
        for (j, &r) in sent[start..end].iter().enumerate() {
            let [_, _, first, _] = table[j];
            let count = 1usize << (2 * requests[r].level);
            answers[r] = Some(
                words[first as usize..first as usize + count]
                    .iter()
                    .map(|&w| {
                        (w & (1 << 16) != 0).then_some(((w & 0xff) as u8, ((w >> 8) & 0xff) as u8))
                    })
                    .collect(),
            );
        }
        start = end;
    }
    Ok(answers)
}

/// [`bake`] with the micro-triangles' alpha ranges looked at on a GPU the caller holds: the
/// same micromap, byte for byte.
pub fn bake_gpu(
    jobs: &mut GpuJobs,
    input: &BakeInput<'_>,
    settings: &BakeSettings,
) -> Result<OpacityMicromap, String> {
    jobs.begin()?;
    let mut failed = None;
    let micromap = bake_with_ranges(input, settings, &mut |plane, requests| {
        if failed.is_some() {
            return vec![None; requests.len()];
        }
        gpu_ranges(jobs, plane, requests).unwrap_or_else(|error| {
            failed = Some(error);
            vec![None; requests.len()]
        })
    });
    match failed {
        Some(error) => Err(error),
        None => Ok(micromap),
    }
}

/// [`bake`] on the device asked for (Phase 57g): identical bytes, so `auto` takes the GPU
/// where there is one and `--verify` holds its micromap to the CPU's byte for byte.
pub fn bake_on(
    input: &BakeInput<'_>,
    settings: &BakeSettings,
    device: ToolDevice,
    verify: bool,
) -> Result<(OpacityMicromap, Ran), String> {
    let compare = |a: &OpacityMicromap, b: &OpacityMicromap| match a == b {
        true => Ok(()),
        false => Err("the micromaps differ".to_owned()),
    };
    let task = Task {
        name: "opacity micromaps",
        equivalence: Equivalence::Identical,
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| bake_gpu(jobs, input, settings),
        || bake(input, settings),
    )
}
