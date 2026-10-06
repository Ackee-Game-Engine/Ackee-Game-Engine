// Light baking on the GPU: `tracer.rs`'s path tracer, ray for ray, on a BVH traversed in
// software (no ray-tracing hardware, so it runs on every GPU of the Full tier).
//
// Each probe draws its random numbers from one SplitMix64 stream, as on the CPU, and a path
// takes as many of them as it bounces: two for its first direction and two more for each
// bounce it continues. Where sample k's numbers start therefore depends on how far every
// earlier sample of the probe went, which is a chain no GPU can walk in parallel. The bake
// breaks it in four passes:
//
// 1. `lengths`: for every probe and every *possible* start (an even draw, as every path takes
//    an even number), how many pairs a path starting there takes. This traces only the rays
//    that decide whether a path goes on -- no shadow rays, no shading -- and most of it is
//    thrown away, which is what reproducing the CPU's numbers costs.
// 2. `chain`: one invocation a probe walks the lengths from draw 0 and writes where each of
//    its samples starts.
// 3. `shade`: one invocation a sample traces its path in full, direct light included, from
//    where the chain says it starts.
// 4. `reduce`: one invocation a probe adds its samples up in sample order, as the CPU does,
//    so the sums are the same run to run (no atomics, no order that depends on scheduling).
//
// SplitMix64 needs 64-bit integers, which WGSL lacks: they are pairs of u32 here (x the low
// word), and `gpu/random.rs` is the same arithmetic in Rust, tested against `tracer::Rng`.

struct Params {
    // The first probe of this dispatch, as an index into the volume, and how many follow.
    probe_base: u32,
    probe_count: u32,
    samples: u32,
    bounces: u32,
    // Possible starts a probe has: samples * (bounces + 1) pairs.
    candidates: u32,
    node_count: u32,
    material_offset: u32,
    directional_offset: u32,
    directional_count: u32,
    local_offset: u32,
    local_count: u32,
    // 0 none, 1 hemisphere, 2 environment cube map, 3 atmosphere table.
    sky_kind: u32,
    // The cube map's face size, or the atmosphere table's columns.
    sky_size: u32,
    // The atmosphere table's rows in each half (below and above the horizon).
    sky_rows: u32,
    // The first invocation of this dispatch of the lengths or shade pass, and how many it has:
    // they are split into dispatches short enough to stay clear of the driver's timeout.
    thread_offset: u32,
    thread_count: u32,
    // Hemisphere: the ambient colour. Environment: the intensity in x. Atmosphere: the sun's
    // direction across the ground in x and z, and the horizon's elevation in y.
    sky: vec4<f32>,
}

struct Node {
    lo: vec3<f32>,
    // Leaves: the first triangle. Interior nodes: the second child.
    start: u32,
    hi: vec3<f32>,
    // Triangles in a leaf; 0 for interior nodes.
    count: u32,
}

// A triangle as Möller-Trumbore wants it: a corner, its two edges and the CPU's own unit
// normal, so the GPU never recomputes a value the CPU computed.
struct Triangle {
    a: vec3<f32>,
    material: u32,
    e1: vec3<f32>,
    pad0: u32,
    e2: vec3<f32>,
    pad1: u32,
    normal: vec3<f32>,
    pad2: u32,
}

struct ProbeIn {
    position: vec3<f32>,
    max_distance: f32,
    // The probe's SplitMix64 seed, low word first.
    seed: vec2<u32>,
    pad: vec2<u32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> nodes: array<Node>;
@group(0) @binding(2) var<storage, read> triangles: array<Triangle>;
// Materials (albedo + double-sided, emissive), directional lights (direction, radiance) and
// local lights (position + range, colour + cone offset, cone direction + cone scale), at the
// offsets `params` gives.
@group(0) @binding(3) var<storage, read> table: array<vec4<f32>>;
// The environment cube map or the atmosphere table, three floats a texel.
@group(0) @binding(4) var<storage, read> sky: array<f32>;
@group(0) @binding(5) var<storage, read> probes: array<ProbeIn>;
@group(0) @binding(6) var<storage, read_write> lengths: array<u32>;
@group(0) @binding(7) var<storage, read_write> starts: array<u32>;
// Per sample: radiance, and the first hit's distance (negative for a back face).
@group(0) @binding(8) var<storage, read_write> records: array<vec4<f32>>;
// Per probe: the four SH sums (rgb) with the distance sum in the first's w and the back-face
// count (bits of a u32) in the second's.
@group(0) @binding(9) var<storage, read_write> sums: array<vec4<f32>>;

const PI: f32 = 3.14159274;
const TAU: f32 = 6.28318548;
const HALF_PI: f32 = 1.57079637;
const MAX_F32: f32 = 3.40282347e38;
const NONE: u32 = 0xffffffffu;
// `bvh::MIN_DISTANCE` and `tracer::SURFACE_OFFSET`.
const MIN_DISTANCE: f32 = 1e-4;
const SURFACE_OFFSET: f32 = 1e-3;
// `ackee_asset::probes::SH_L0` and `SH_L1`; `gpu.rs` checks they still agree.
const SH_L0: f32 = 0.282095;
const SH_L1: f32 = 0.488603;

// ---- SplitMix64 on pairs of u32 ------------------------------------------------------------

// a * b, all 64 bits of it, from four 16-bit products.
fn mul_wide(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xffffu;
    let a1 = a >> 16u;
    let b0 = b & 0xffffu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let middle = p01 + p10;
    let middle_carry = select(0u, 0x10000u, middle < p01);
    let lo = p00 + (middle << 16u);
    let lo_carry = select(0u, 1u, lo < p00);
    return vec2<u32>(lo, p11 + (middle >> 16u) + middle_carry + lo_carry);
}

// The low 64 bits of a * b.
fn mul64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let low = mul_wide(a.x, b.x);
    return vec2<u32>(low.x, low.y + a.x * b.y + a.y * b.x);
}

fn add64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let lo = a.x + b.x;
    return vec2<u32>(lo, a.y + b.y + select(0u, 1u, lo < a.x));
}

// a >> s for 0 < s < 32.
fn shr64(a: vec2<u32>, s: u32) -> vec2<u32> {
    return vec2<u32>((a.x >> s) | (a.y << (32u - s)), a.y >> s);
}

const GAMMA: vec2<u32> = vec2<u32>(0x7f4a7c15u, 0x9e3779b9u);
const MIX1: vec2<u32> = vec2<u32>(0x1ce4e5b9u, 0xbf58476du);
const MIX2: vec2<u32> = vec2<u32>(0x133111ebu, 0x94d049bbu);

// Draw `n` (from 0) of the stream seeded `seed`: SplitMix64's state only ever moves by GAMMA,
// so any draw is reached directly, which is what lets a path start anywhere in the stream.
fn draw(seed: vec2<u32>, n: u32) -> f32 {
    var z = add64(seed, mul64(vec2<u32>(n + 1u, 0u), GAMMA));
    z = mul64(z ^ shr64(z, 30u), MIX1);
    z = mul64(z ^ shr64(z, 27u), MIX2);
    z = z ^ shr64(z, 31u);
    // The top 24 bits over 2^24, exactly as `Rng::next_f32`.
    return f32(z.y >> 8u) / 16777216.0;
}

struct Rng {
    seed: vec2<u32>,
    n: u32,
}

fn next_f32(rng: ptr<function, Rng>) -> f32 {
    let value = draw((*rng).seed, (*rng).n);
    (*rng).n = (*rng).n + 1u;
    return value;
}

// ---- glam's vector maths, in glam's order ---------------------------------------------------

fn dot3(a: vec3<f32>, b: vec3<f32>) -> f32 {
    return (a.x * b.x) + (a.y * b.y) + (a.z * b.z);
}

fn cross3(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(a.y * b.z - b.y * a.z, a.z * b.x - b.z * a.x, a.x * b.y - b.x * a.y);
}

fn normalize_or(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let rcp = 1.0 / sqrt(dot3(v, v));
    if rcp > 0.0 && rcp <= MAX_F32 {
        return v * rcp;
    }
    return fallback;
}

fn negative(x: f32) -> bool {
    return (bitcast<u32>(x) & 0x80000000u) != 0u;
}

// `f32::signum`: -1 for -0.0, which WGSL's `sign` would call 0.
fn signum(x: f32) -> f32 {
    return select(1.0, -1.0, negative(x));
}

fn uniform_sphere(u: f32, v: f32) -> vec3<f32> {
    let z = 1.0 - 2.0 * u;
    let r = sqrt(max(1.0 - z * z, 0.0));
    let phi = TAU * v;
    return vec3<f32>(r * cos(phi), r * sin(phi), z);
}

fn cosine_hemisphere(normal: vec3<f32>, u: f32, v: f32) -> vec3<f32> {
    let r = sqrt(u);
    let phi = TAU * v;
    // `Vec3::any_orthonormal_pair` (Duff et al.).
    let s = signum(normal.z);
    let a = -1.0 / (s + normal.z);
    let b = normal.x * normal.y * a;
    let tangent = vec3<f32>(1.0 + s * normal.x * normal.x * a, s * b, -s * normal.x);
    let bitangent = vec3<f32>(b, s + normal.y * normal.y * a, -normal.y);
    let d = tangent * (r * cos(phi)) + bitangent * (r * sin(phi))
        + normal * sqrt(max(1.0 - u, 0.0));
    return normalize_or(d, normal);
}

// ---- The BVH ------------------------------------------------------------------------------

// Möller-Trumbore, as `Triangle::intersect`: the distance, or -1.
fn hit_triangle(index: u32, origin: vec3<f32>, direction: vec3<f32>, max_distance: f32) -> f32 {
    let t = triangles[index];
    let p = cross3(direction, t.e2);
    let det = dot3(t.e1, p);
    if abs(det) < 1e-12 {
        return -1.0;
    }
    let inverse = 1.0 / det;
    let s = origin - t.a;
    let u = dot3(s, p) * inverse;
    if !(u >= 0.0 && u <= 1.0) {
        return -1.0;
    }
    let q = cross3(s, t.e1);
    let v = dot3(direction, q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return -1.0;
    }
    let distance = dot3(t.e2, q) * inverse;
    if distance > MIN_DISTANCE && distance < max_distance {
        return distance;
    }
    return -1.0;
}

// The slab test: the entry distance, or -1 when the ray misses the box before `limit`.
fn entry(index: u32, origin: vec3<f32>, inverse: vec3<f32>, limit: f32) -> f32 {
    let node = nodes[index];
    let t1 = (node.lo - origin) * inverse;
    let t2 = (node.hi - origin) * inverse;
    let near_ = min(t1, t2);
    let far_ = max(t1, t2);
    let near = max(max(max(near_.x, near_.y), near_.z), 0.0);
    let far = min(min(min(far_.x, far_.y), far_.z), limit);
    if near <= far {
        return near;
    }
    return -1.0;
}

// The inverse direction, with zero components nudged so the slab test never takes 0 * inf.
fn inverse_direction(d: vec3<f32>) -> vec3<f32> {
    let tiny = vec3<f32>(
        select(1e-20, -1e-20, negative(d.x)),
        select(1e-20, -1e-20, negative(d.y)),
        select(1e-20, -1e-20, negative(d.z)),
    );
    return 1.0 / select(d, tiny, abs(d) < abs(tiny));
}

struct Hit {
    distance: f32,
    triangle: u32,
}

// `Bvh::intersect`: the closest hit, nearer children first, in the CPU's order.
fn closest(origin: vec3<f32>, direction: vec3<f32>) -> Hit {
    var hit = Hit(MAX_F32, NONE);
    if params.node_count == 0u {
        return hit;
    }
    let inverse = inverse_direction(direction);
    var limit = MAX_F32;
    var stack: array<u32, 64>;
    stack[0] = 0u;
    var top = 1u;
    while top > 0u {
        top = top - 1u;
        let index = stack[top];
        if entry(index, origin, inverse, limit) < 0.0 {
            continue;
        }
        let node = nodes[index];
        if node.count > 0u {
            for (var i = node.start; i < node.start + node.count; i = i + 1u) {
                let t = hit_triangle(i, origin, direction, limit);
                if t > 0.0 {
                    limit = t;
                    hit = Hit(t, i);
                }
            }
            continue;
        }
        let first = index + 1u;
        let second = node.start;
        let ta = entry(first, origin, inverse, limit);
        let tb = entry(second, origin, inverse, limit);
        // Push the farther child first, so the nearer one is visited first.
        if ta >= 0.0 && tb >= 0.0 && tb < ta {
            stack[top] = first;
            stack[top + 1u] = second;
        } else {
            stack[top] = second;
            stack[top + 1u] = first;
        }
        top = top + 2u;
    }
    return hit;
}

// `Bvh::occluded`: whether anything blocks the ray before `max_distance`.
fn occluded(origin: vec3<f32>, direction: vec3<f32>, max_distance: f32) -> bool {
    if params.node_count == 0u {
        return false;
    }
    let inverse = inverse_direction(direction);
    var stack: array<u32, 64>;
    stack[0] = 0u;
    var top = 1u;
    while top > 0u {
        top = top - 1u;
        let index = stack[top];
        if entry(index, origin, inverse, max_distance) < 0.0 {
            continue;
        }
        let node = nodes[index];
        if node.count > 0u {
            for (var i = node.start; i < node.start + node.count; i = i + 1u) {
                if hit_triangle(i, origin, direction, max_distance) > 0.0 {
                    return true;
                }
            }
            continue;
        }
        let first = index + 1u;
        let second = node.start;
        let ta = entry(first, origin, inverse, max_distance);
        let tb = entry(second, origin, inverse, max_distance);
        if ta >= 0.0 && tb >= 0.0 && tb < ta {
            stack[top] = first;
            stack[top + 1u] = second;
        } else {
            stack[top] = second;
            stack[top + 1u] = first;
        }
        top = top + 2u;
    }
    return false;
}

// ---- The scene ----------------------------------------------------------------------------

struct Material {
    albedo: vec3<f32>,
    emissive: vec3<f32>,
    double_sided: bool,
}

fn material(index: u32) -> Material {
    let a = table[params.material_offset + index * 2u];
    let b = table[params.material_offset + index * 2u + 1u];
    return Material(a.xyz, b.xyz, a.w != 0.0);
}

// `BakeScene::direct_light`.
fn direct_light(position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    var light = vec3<f32>(0.0);
    for (var i = 0u; i < params.directional_count; i = i + 1u) {
        let direction = table[params.directional_offset + i * 2u].xyz;
        let radiance = table[params.directional_offset + i * 2u + 1u].xyz;
        let l = -direction;
        let n_dot_l = dot3(normal, l);
        if n_dot_l > 0.0 && !occluded(position, l, MAX_F32) {
            light = light + radiance * n_dot_l;
        }
    }
    for (var i = 0u; i < params.local_count; i = i + 1u) {
        let base = params.local_offset + i * 3u;
        let place = table[base];
        let colour = table[base + 1u];
        let cone = table[base + 2u];
        let to_light = place.xyz - position;
        let distance_squared = max(dot3(to_light, to_light), 1e-4);
        let range_squared = place.w * place.w;
        if distance_squared >= range_squared {
            continue;
        }
        let distance = sqrt(distance_squared);
        let l = to_light / distance;
        let n_dot_l = dot3(normal, l);
        if n_dot_l <= 0.0 {
            continue;
        }
        let ratio = distance_squared / range_squared;
        let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
        var attenuation = window * window / distance_squared;
        if cone.w > 0.0 {
            let c = clamp(dot3(-l, cone.xyz) * cone.w + colour.w, 0.0, 1.0);
            attenuation = attenuation * (c * c);
        }
        if attenuation > 0.0 && !occluded(position, l, distance) {
            light = light + colour.xyz * attenuation * n_dot_l;
        }
    }
    return light;
}

fn sky_texel(index: u32) -> vec3<f32> {
    return vec3<f32>(sky[index * 3u], sky[index * 3u + 1u], sky[index * 3u + 2u]);
}

fn lerp3(a: vec3<f32>, b: vec3<f32>, s: f32) -> vec3<f32> {
    return a * (1.0 - s) + b * s;
}

// `CubeMap::sample`: bilinear, clamped at face edges.
fn cube_sample(d: vec3<f32>) -> vec3<f32> {
    let a = abs(d);
    var face: u32;
    var u: f32;
    var v: f32;
    if a.x >= a.y && a.x >= a.z {
        if d.x > 0.0 {
            face = 0u; u = -d.z / a.x; v = -d.y / a.x;
        } else {
            face = 1u; u = d.z / a.x; v = -d.y / a.x;
        }
    } else if a.y >= a.z {
        if d.y > 0.0 {
            face = 2u; u = d.x / a.y; v = d.z / a.y;
        } else {
            face = 3u; u = d.x / a.y; v = -d.z / a.y;
        }
    } else if d.z > 0.0 {
        face = 4u; u = d.x / a.z; v = -d.y / a.z;
    } else {
        face = 5u; u = -d.x / a.z; v = -d.y / a.z;
    }
    let size = params.sky_size;
    let largest = f32(size - 1u);
    let x = clamp((u + 1.0) * 0.5 * f32(size) - 0.5, 0.0, largest);
    let y = clamp((v + 1.0) * 0.5 * f32(size) - 0.5, 0.0, largest);
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, size - 1u);
    let y1 = min(y0 + 1u, size - 1u);
    let fx = x - f32(x0);
    let fy = y - f32(y0);
    let base = face * size * size;
    let top = lerp3(sky_texel(base + y0 * size + x0), sky_texel(base + y0 * size + x1), fx);
    let bottom = lerp3(sky_texel(base + y1 * size + x0), sky_texel(base + y1 * size + x1), fx);
    return lerp3(top, bottom, fy);
}

// The tabulated atmosphere (`gpu/sky.rs`, which has the same lookup in Rust): columns by
// azimuth from the sun, 0 to pi (the sky is mirror-symmetric about the sun's vertical plane),
// and rows by elevation in two halves that meet at the horizon and are never interpolated
// across it, each axis spaced by the square root of its angle.
fn atmosphere_sample(d: vec3<f32>) -> vec3<f32> {
    let latitude = asin(clamp(d.y, -1.0, 1.0));
    let horizon = params.sky.y;
    let half_rows = params.sky_rows;
    let half = f32(half_rows - 1u);
    var y: f32;
    var last: u32;
    if latitude >= horizon {
        let s = sqrt(clamp((latitude - horizon) / (HALF_PI - horizon), 0.0, 1.0));
        y = f32(half_rows) + s * half;
        last = 2u * half_rows - 1u;
    } else {
        let g = sqrt(clamp((horizon - latitude) / (horizon + HALF_PI), 0.0, 1.0));
        y = half - g * half;
        last = half_rows - 1u;
    }
    let sx = params.sky.x;
    let sz = params.sky.z;
    let along = d.x * sx + d.z * sz;
    let across = d.x * sz - d.z * sx;
    var azimuth = 0.0;
    if along != 0.0 || across != 0.0 {
        azimuth = abs(atan2(across, along));
    }
    let u = sqrt(clamp(azimuth / PI, 0.0, 1.0));
    let columns = params.sky_size;
    let x = u * f32(columns - 1u);
    let x0 = min(u32(floor(x)), columns - 1u);
    let y0 = min(u32(floor(y)), last);
    let x1 = min(x0 + 1u, columns - 1u);
    let y1 = min(y0 + 1u, last);
    let fx = x - f32(x0);
    let fy = y - f32(y0);
    let top = lerp3(sky_texel(y0 * columns + x0), sky_texel(y0 * columns + x1), fx);
    let bottom = lerp3(sky_texel(y1 * columns + x0), sky_texel(y1 * columns + x1), fx);
    return lerp3(top, bottom, fy);
}

// `Sky::radiance`.
fn sky_radiance(d: vec3<f32>) -> vec3<f32> {
    var radiance = vec3<f32>(0.0);
    switch params.sky_kind {
        case 1u: {
            radiance = params.sky.xyz * (0.6 + 0.4 * d.y);
        }
        case 2u: {
            radiance = cube_sample(d) * params.sky.x;
        }
        case 3u: {
            radiance = atmosphere_sample(d);
        }
        default: {}
    }
    return radiance;
}

// ---- The passes ---------------------------------------------------------------------------

// This invocation's place in a sliced pass, or NONE past the end of its slice (a dispatch is
// rounded up to whole workgroups and whole rows of them).
fn flat_index(id: vec3<u32>, groups: vec3<u32>) -> u32 {
    let local = id.x + id.y * groups.x * 64u;
    if local >= params.thread_count {
        return NONE;
    }
    return params.thread_offset + local;
}

@compute @workgroup_size(64)
fn lengths_pass(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let index = flat_index(id, groups);
    if index >= params.probe_count * params.candidates {
        return;
    }
    let local_probe = index / params.candidates;
    let pair = index % params.candidates;
    let probe = probes[params.probe_base + local_probe];
    var rng = Rng(probe.seed, pair * 2u);
    let u = next_f32(&rng);
    let v = next_f32(&rng);
    var direction = uniform_sphere(u, v);
    var origin = probe.position;
    var pairs = 1u;
    // Only the rays before the last bounce decide whether a path goes on; whatever the last
    // one hits, the path draws nothing more.
    for (var depth = 0u; depth < params.bounces; depth = depth + 1u) {
        let hit = closest(origin, direction);
        if hit.triangle == NONE {
            break;
        }
        let t = triangles[hit.triangle];
        let m = material(t.material);
        var normal = t.normal;
        let front = dot3(normal, direction) < 0.0;
        if !front {
            if !m.double_sided {
                break;
            }
            normal = -normal;
        }
        if all(m.albedo == vec3<f32>(0.0)) {
            break;
        }
        origin = origin + direction * hit.distance + normal * SURFACE_OFFSET;
        let a = next_f32(&rng);
        let b = next_f32(&rng);
        direction = cosine_hemisphere(normal, a, b);
        pairs = pairs + 1u;
    }
    lengths[index] = pairs;
}

@compute @workgroup_size(64)
fn chain_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    let local_probe = id.x;
    if local_probe >= params.probe_count {
        return;
    }
    let base = local_probe * params.candidates;
    var pair = 0u;
    for (var k = 0u; k < params.samples; k = k + 1u) {
        starts[local_probe * params.samples + k] = pair;
        pair = min(pair + lengths[base + pair], params.candidates - 1u);
    }
}

@compute @workgroup_size(64)
fn shade_pass(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let index = flat_index(id, groups);
    if index >= params.probe_count * params.samples {
        return;
    }
    let local_probe = index / params.samples;
    let probe = probes[params.probe_base + local_probe];
    var rng = Rng(probe.seed, starts[index] * 2u);
    let u = next_f32(&rng);
    let v = next_f32(&rng);
    var direction = uniform_sphere(u, v);
    var origin = probe.position;
    // `trace_path`.
    var first = probe.max_distance;
    var radiance = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    for (var depth = 0u; depth <= params.bounces; depth = depth + 1u) {
        let hit = closest(origin, direction);
        if hit.triangle == NONE {
            radiance = radiance + throughput * sky_radiance(direction);
            break;
        }
        let t = triangles[hit.triangle];
        let m = material(t.material);
        var normal = t.normal;
        let front = dot3(normal, direction) < 0.0;
        if depth == 0u {
            let d = min(hit.distance, probe.max_distance);
            first = select(-d, d, front || m.double_sided);
        }
        if !front {
            if !m.double_sided {
                break;
            }
            normal = -normal;
        }
        let position = origin + direction * hit.distance + normal * SURFACE_OFFSET;
        radiance = radiance + throughput * m.emissive;
        if all(m.albedo == vec3<f32>(0.0)) {
            break;
        }
        radiance = radiance + throughput * m.albedo * direct_light(position, normal) / PI;
        if depth == params.bounces {
            break;
        }
        throughput = throughput * m.albedo;
        origin = position;
        let a = next_f32(&rng);
        let b = next_f32(&rng);
        direction = cosine_hemisphere(normal, a, b);
    }
    records[index] = vec4<f32>(radiance, first);
}

@compute @workgroup_size(64)
fn reduce_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    let local_probe = id.x;
    if local_probe >= params.probe_count {
        return;
    }
    let probe = probes[params.probe_base + local_probe];
    var sh0 = vec3<f32>(0.0);
    var sh1 = vec3<f32>(0.0);
    var sh2 = vec3<f32>(0.0);
    var sh3 = vec3<f32>(0.0);
    var distance = 0.0;
    var backfaces = 0u;
    for (var k = 0u; k < params.samples; k = k + 1u) {
        let index = local_probe * params.samples + k;
        let record = records[index];
        var rng = Rng(probe.seed, starts[index] * 2u);
        let u = next_f32(&rng);
        let v = next_f32(&rng);
        let direction = uniform_sphere(u, v);
        if negative(record.w) {
            distance = distance + -record.w;
            backfaces = backfaces + 1u;
        } else {
            distance = distance + record.w;
        }
        let radiance = record.xyz;
        sh0 = sh0 + radiance * SH_L0;
        sh1 = sh1 + radiance * (SH_L1 * direction.y);
        sh2 = sh2 + radiance * (SH_L1 * direction.z);
        sh3 = sh3 + radiance * (SH_L1 * direction.x);
    }
    let out = (params.probe_base + local_probe) * 4u;
    sums[out] = vec4<f32>(sh0, distance);
    sums[out + 1u] = vec4<f32>(sh1, bitcast<f32>(backfaces));
    sums[out + 2u] = vec4<f32>(sh2, 0.0);
    sums[out + 3u] = vec4<f32>(sh3, 0.0);
}

// The first draws of a stream, for the tests: `records[i].x` is draw `i` of probe 0's seed.
@compute @workgroup_size(64)
fn random_pass(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= params.samples {
        return;
    }
    let seed = probes[0].seed;
    records[id.x] = vec4<f32>(draw(seed, id.x), 0.0, 0.0, 0.0);
}
