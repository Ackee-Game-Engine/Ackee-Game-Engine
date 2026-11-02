// The FFT ocean (water.rs, Phase 52b, Full tier): the short waves of an ocean's spectrum, above
// the band its Gerstner waves hold, moved to the frame's time and transformed into tiles of
// displacement and slope by Tessendorf's method. Visual only: nothing on the CPU reads it.
//
// Each of the three cascades is a tile of N x N points. Its starting spectrum h0(k) comes from
// the CPU (`ackee_water::spectrum`), drawn from the body's seed. Each frame:
//
//   1. cs_evolve moves every point's spectrum to the frame's time and forms the eight spectra the
//      surface needs (the height, the horizontal displacement, their slopes and the displacement's
//      derivatives), packed two real fields to a complex one: A + iB transforms to a + ib when A
//      and B are spectra of real fields.
//   2. cs_fft_rows and cs_fft_columns transform them, a workgroup per line, in shared memory.
//   3. cs_pack scales them by the weather and the choppiness and writes the two textures the
//      water shader samples: displacement (x, y, z and dDx/dz) and slopes (dh/dx, dh/dz, dDx/dx,
//      dDz/dz), one layer per cascade.

const N: u32 = 128u;
const LOG_N: u32 = 7u;
const FIELDS: u32 = 4u;
const TAU: f32 = 6.2831853;

struct FftParams {
    // x: seconds into the sea's repeat; y: how high (the weather's scale); z: the choppiness
    time: vec4<f32>,
    // x, y, z: each cascade's tile, metres
    sizes: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: FftParams;
// Per cascade, per point: h0(k) in xy and h0(-k) in zw
@group(0) @binding(1) var<storage, read> h0: array<vec4<f32>>;
// Per cascade, per point: the angular frequency
@group(0) @binding(2) var<storage, read> omega: array<f32>;
// Per cascade, per packed field, row by row: the spectra, transformed in place
@group(0) @binding(3) var<storage, read_write> spectra: array<vec2<f32>>;
@group(0) @binding(4) var displacement: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(5) var slopes: texture_storage_2d_array<rgba16float, write>;

fn cmul(a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

// i times a complex number.
fn times_i(a: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(-a.y, a.x);
}

fn signed_index(i: u32) -> f32 {
    return select(f32(i), f32(i) - f32(N), i >= N / 2u);
}

@compute @workgroup_size(8, 8, 1)
fn cs_evolve(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= N || id.y >= N {
        return;
    }
    let c = id.z;
    let slot = c * N * N + id.y * N + id.x;
    let a = h0[slot];
    let phase = omega[slot] * params.time.x;
    let e = vec2<f32>(cos(phase), sin(phase));
    // h0(k) e^{-iwt} + conj(h0(-k)) e^{iwt}: waves running along their wavevectors.
    let h = cmul(a.xy, vec2<f32>(e.x, -e.y)) + cmul(vec2<f32>(a.z, -a.w), e);
    let k = vec2<f32>(signed_index(id.x), signed_index(id.y)) * (TAU / params.sizes[c]);
    let length_k = length(k);
    let inverse = select(0.0, 1.0 / length_k, length_k > 1e-6);
    let ih = times_i(h);
    // The horizontal displacement i k/|k| h, moving points toward the crests.
    let dx = ih * (k.x * inverse);
    let dz = ih * (k.y * inverse);
    // Slopes i k h, and the displacement's derivatives -k k / |k| h.
    let hx = ih * k.x;
    let hz = ih * k.y;
    let dxx = -h * (k.x * k.x * inverse);
    let dzz = -h * (k.y * k.y * inverse);
    let dxz = -h * (k.x * k.y * inverse);
    let base = (c * FIELDS) * N * N + id.y * N + id.x;
    spectra[base] = dx + times_i(dz);
    spectra[base + N * N] = h + times_i(hx);
    spectra[base + 2u * N * N] = hz + times_i(dxx);
    spectra[base + 3u * N * N] = dzz + times_i(dxz);
}

var<workgroup> fft_line: array<vec2<f32>, 128>;

// The inverse transform of one line of N points, `stride` apart from `base`, in place: a
// workgroup of N / 2 invocations, one butterfly each per stage.
fn transform_line(base: u32, stride: u32, t: u32) {
    let first = t;
    let second = t + N / 2u;
    fft_line[reverseBits(first) >> (32u - LOG_N)] = spectra[base + first * stride];
    fft_line[reverseBits(second) >> (32u - LOG_N)] = spectra[base + second * stride];
    workgroupBarrier();
    for (var stage = 0u; stage < LOG_N; stage++) {
        let half = 1u << stage;
        let k = t % half;
        let i0 = (t / half) * half * 2u + k;
        let i1 = i0 + half;
        let angle = TAU * f32(k) / f32(half * 2u);
        let w = vec2<f32>(cos(angle), sin(angle));
        let a = fft_line[i0];
        let b = cmul(fft_line[i1], w);
        fft_line[i0] = a + b;
        fft_line[i1] = a - b;
        workgroupBarrier();
    }
    spectra[base + first * stride] = fft_line[first];
    spectra[base + second * stride] = fft_line[second];
}

// A workgroup per row (x) of each cascade's packed field (y).
@compute @workgroup_size(64, 1, 1)
fn cs_fft_rows(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    transform_line(group.y * N * N + group.x * N, 1u, local.x);
}

// A workgroup per column (x) of each cascade's packed field (y).
@compute @workgroup_size(64, 1, 1)
fn cs_fft_columns(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    transform_line(group.y * N * N + group.x, N, local.x);
}

@compute @workgroup_size(8, 8, 1)
fn cs_pack(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= N || id.y >= N {
        return;
    }
    let c = id.z;
    let base = (c * FIELDS) * N * N + id.y * N + id.x;
    let f0 = spectra[base];
    let f1 = spectra[base + N * N];
    let f2 = spectra[base + 2u * N * N];
    let f3 = spectra[base + 3u * N * N];
    let height = params.time.y;
    let chop = params.time.z;
    let at = vec2<i32>(i32(id.x), i32(id.y));
    textureStore(displacement, at, i32(c), vec4<f32>(chop * f0.x, f1.x, chop * f0.y, chop * f3.y) * height);
    textureStore(slopes, at, i32(c), vec4<f32>(f1.y, f2.x, chop * f2.y, chop * f3.x) * height);
}
