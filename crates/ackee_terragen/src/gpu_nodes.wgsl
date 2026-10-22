// Generator graph nodes on the GPU (gpu.rs, Phase 51b): the point nodes, the filters that read
// a neighbourhood, and the warp, each a dispatch over one region of the terrain's samples. The
// noise is the CPU's (noise.rs) operation for operation; transcendental functions are the
// GPU's own, which is why the GPU path is held to the CPU within a tolerance rather than to its
// bits.

struct Params {
    // The region's first sample in the terrain's grid, and its size.
    origin: vec2<i32>,
    size: vec2<u32>,
    // Which node (`Kind` in gpu.rs).
    kind: u32,
    seed: u32,
    // Integers a node needs: octaves, a blur's radius, a curve's points.
    count: u32,
    flag: u32,
    // Samples across the terrain along X; metres between samples; metres a height of 1 is.
    samples_x: f32,
    spacing: f32,
    range: f32,
    depth_ratio: f32,
    a: vec4<f32>,
    b: vec4<f32>,
    c: vec4<f32>,
    d: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> in0: array<f32>;
@group(0) @binding(2) var<storage, read> in1: array<f32>;
@group(0) @binding(3) var<storage, read> in2: array<f32>;
@group(0) @binding(4) var<storage, read_write> out: array<f32>;

fn hash(x: i32, y: i32, seed: u32) -> u32 {
    var h = (bitcast<u32>(x) * 0x8da6b343u) ^ (bitcast<u32>(y) * 0xd8163841u) ^ (seed * 0xcb1ab31fu);
    h = h ^ (h >> 16u);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15u);
    h = h * 0x846ca68bu;
    return h ^ (h >> 16u);
}

fn gradient(x: i32, y: i32, seed: u32) -> vec2<f32> {
    let r = 0.70710677;
    var directions = array<vec2<f32>, 16>(
        vec2<f32>(1.0, 0.0), vec2<f32>(0.9238795, 0.3826834), vec2<f32>(r, r), vec2<f32>(0.3826834, 0.9238795),
        vec2<f32>(0.0, 1.0), vec2<f32>(-0.3826834, 0.9238795), vec2<f32>(-r, r), vec2<f32>(-0.9238795, 0.3826834),
        vec2<f32>(-1.0, 0.0), vec2<f32>(-0.9238795, -0.3826834), vec2<f32>(-r, -r), vec2<f32>(-0.3826834, -0.9238795),
        vec2<f32>(0.0, -1.0), vec2<f32>(0.3826834, -0.9238795), vec2<f32>(r, -r), vec2<f32>(0.9238795, -0.3826834),
    );
    return directions[hash(x, y, seed) & 15u];
}

fn fade(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn perlin(x: f32, y: f32, seed: u32) -> f32 {
    let x0 = floor(x);
    let y0 = floor(y);
    let fx = x - x0;
    let fy = y - y0;
    let ix = i32(x0);
    let iy = i32(y0);
    let n00 = dot(gradient(ix, iy, seed), vec2<f32>(fx, fy));
    let n10 = dot(gradient(ix + 1, iy, seed), vec2<f32>(fx - 1.0, fy));
    let n01 = dot(gradient(ix, iy + 1, seed), vec2<f32>(fx, fy - 1.0));
    let n11 = dot(gradient(ix + 1, iy + 1, seed), vec2<f32>(fx - 1.0, fy - 1.0));
    let u = fade(fx);
    let v = fade(fy);
    let top = n00 + (n10 - n00) * u;
    let bottom = n01 + (n11 - n01) * u;
    return (top + (bottom - top) * v) * 1.4142135;
}

// kind 0 fbm, 1 billow, 2 ridged
fn fractal(kind: u32, x: f32, y: f32, seed: u32, octaves: u32, lacunarity: f32, gain: f32) -> f32 {
    var sum = 0.0;
    var amplitude = 1.0;
    var total = 0.0;
    var frequency = 1.0;
    var weight = 1.0;
    for (var octave = 0u; octave < max(octaves, 1u); octave++) {
        let n = perlin(x * frequency, y * frequency, seed + octave * 7919u);
        var value = n;
        if kind == 1u {
            value = abs(n);
        } else if kind == 2u {
            let ridge = (1.0 - abs(n)) * (1.0 - abs(n));
            value = ridge * weight;
            weight = clamp(ridge * 2.0, 0.0, 1.0);
        }
        sum += value * amplitude;
        total += amplitude;
        amplitude *= gain;
        frequency *= lacunarity;
    }
    return sum / max(total, 1e-6);
}

fn worley(x: f32, y: f32, seed: u32, jitter: f32) -> f32 {
    let cx = i32(floor(x));
    let cy = i32(floor(y));
    var nearest = 3.4e38;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let px = cx + dx;
            let py = cy + dy;
            let h = hash(px, py, seed);
            let jx = f32(h & 0xffffu) / 65535.0;
            let jy = f32(h >> 16u) / 65535.0;
            let fx = f32(px) + 0.5 + (jx - 0.5) * jitter;
            let fy = f32(py) + 0.5 + (jy - 0.5) * jitter;
            nearest = min(nearest, sqrt((fx - x) * (fx - x) + (fy - y) * (fy - y)));
        }
    }
    return min(nearest / 1.5, 1.0);
}

fn curl(x: f32, y: f32, seed: u32) -> vec2<f32> {
    let e = 1e-2;
    let dpdy = (perlin(x, y + e, seed) - perlin(x, y - e, seed)) / (2.0 * e);
    let dpdx = (perlin(x + e, y, seed) - perlin(x - e, y, seed)) / (2.0 * e);
    return vec2<f32>(dpdy, -dpdx);
}

fn band(v: f32, lo: f32, hi: f32, blend: f32) -> f32 {
    if v < lo {
        return max(1.0 - (lo - v) / blend, 0.0);
    } else if v > hi {
        return max(1.0 - (v - hi) / blend, 0.0);
    }
    return 1.0;
}

fn index_of(x: i32, z: i32) -> u32 {
    let cx = clamp(x, 0, i32(p.size.x) - 1);
    let cz = clamp(z, 0, i32(p.size.y) - 1);
    return u32(cz) * p.size.x + u32(cx);
}

fn read0(x: i32, z: i32) -> f32 {
    return in0[index_of(x, z)];
}

fn curve_point(k: u32) -> vec2<f32> {
    var all = array<vec4<f32>, 4>(p.a, p.b, p.c, p.d);
    let v = all[k / 2u];
    if k % 2u == 0u {
        return v.xy;
    }
    return v.zw;
}

fn slope_at(x: i32, z: i32) -> f32 {
    let gx = (read0(x + 1, z) - read0(x - 1, z)) * p.range / (2.0 * p.spacing);
    let gz = (read0(x, z + 1) - read0(x, z - 1)) * p.range / (2.0 * p.spacing);
    return degrees(atan(sqrt(gx * gx + gz * gz)));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.size.x || id.y >= p.size.y {
        return;
    }
    let x = i32(id.x);
    let z = i32(id.y);
    let i = id.y * p.size.x + id.x;
    let gx = p.origin.x + x;
    let gz = p.origin.y + z;
    let u = f32(gx) / p.samples_x;
    let v = f32(gz) / p.samples_x;
    var value = 0.0;
    switch p.kind {
        // Fractal noise: a.x frequency, a.y lacunarity, a.z gain; count octaves; flag the kind.
        case 0u: {
            let f = p.a.x;
            value = fractal(p.flag, u * f, v * f, p.seed, p.count, p.a.y, p.a.z);
            if p.flag == 0u {
                value = value * 0.5 + 0.5;
            }
        }
        case 1u: {
            value = worley(u * p.a.x, v * p.a.x, p.seed, p.a.y);
        }
        case 2u: {
            value = p.a.x;
        }
        // Ramp: a.xy from, a.zw to.
        case 3u: {
            let dx = p.a.z - p.a.x;
            let dz = p.a.w - p.a.y;
            let length = max(dx * dx + dz * dz, 1e-12);
            value = clamp(((u - p.a.x) * dx + (v - p.a.y) * dz) / length, 0.0, 1.0);
        }
        // Island: a.x radius, a.y power.
        case 4u: {
            let dx = u - 0.5;
            let dz = v - p.depth_ratio * 0.5;
            let d = sqrt(dx * dx + dz * dz);
            let t = clamp((0.5 - d) / max(0.5 - p.a.x, 1e-3), 0.0, 1.0);
            value = select(pow(t, p.a.y), 1.0, d <= p.a.x);
            if t == 0.0 && d > p.a.x {
                value = 0.0;
            }
        }
        // Mountain: a.xy centre, a.z radius, a.w height.
        case 5u: {
            let d = sqrt((u - p.a.x) * (u - p.a.x) + (v - p.a.y) * (v - p.a.y)) / max(p.a.z, 1e-4);
            if d < 1.0 {
                let c = cos(d * 1.5707964);
                value = p.a.w * c * c;
            }
        }
        // Crater: a.xy centre, a.z radius, a.w depth, b.x rim.
        case 6u: {
            let d = sqrt((u - p.a.x) * (u - p.a.x) + (v - p.a.y) * (v - p.a.y)) / max(p.a.z, 1e-4);
            if d < 1.0 {
                value = -p.a.w * (1.0 - d * d) + p.b.x * (d * d * d) * (d * d * d);
            } else {
                value = p.b.x * exp(-(d - 1.0) * 4.0);
            }
        }
        // Plateau: a.x height, a.y sharpness.
        case 7u: {
            let h = in0[i];
            value = h;
            if h > p.a.x {
                value = p.a.x + (h - p.a.x) / (1.0 + p.a.y * (h - p.a.x) * 10.0);
            }
        }
        case 8u: {
            value = in0[i] + in1[i];
        }
        case 9u: {
            value = in0[i] - in1[i];
        }
        case 10u: {
            value = in0[i] * in1[i];
        }
        case 11u: {
            value = max(in0[i], in1[i]);
        }
        case 12u: {
            value = min(in0[i], in1[i]);
        }
        // Lerp: a + (b - a) t.
        case 13u: {
            value = in0[i] + (in1[i] - in0[i]) * clamp(in2[i], 0.0, 1.0);
        }
        // Mask: input where the mask is 1, otherwise where it is 0.
        case 14u: {
            let o = in2[i];
            value = o + (in0[i] - o) * clamp(in1[i], 0.0, 1.0);
        }
        // Scale: a.x scale, a.y offset.
        case 15u: {
            value = in0[i] * p.a.x + p.a.y;
        }
        // Terrace: a.x steps, a.y sharpness.
        case 16u: {
            let n = max(p.a.x, 1.0);
            let s = clamp(p.a.y, 0.0, 1.0);
            let scaled = in0[i] * n;
            let base = floor(scaled);
            let t = scaled - base;
            let edge = max(t - (1.0 - s * 0.9), 0.0) / max(s * 0.9, 1e-3);
            value = (base + edge * edge * (3.0 - 2.0 * edge)) / n;
        }
        // Curve: count points in a..d.
        case 17u: {
            let h = in0[i];
            value = h;
            if p.count == 1u {
                value = curve_point(0u).y;
            } else if p.count > 1u {
                let first = curve_point(0u);
                value = curve_point(p.count - 1u).y;
                if h <= first.x {
                    value = first.y;
                } else {
                    for (var k = 1u; k < p.count; k++) {
                        let a = curve_point(k - 1u);
                        let b = curve_point(k);
                        if h <= b.x {
                            value = a.y + (b.y - a.y) * (h - a.x) / max(b.x - a.x, 1e-6);
                            break;
                        }
                    }
                }
            }
        }
        // Clamp: a.x min, a.y max.
        case 18u: {
            value = clamp(in0[i], p.a.x, p.a.y);
        }
        // Level: a.xy in, a.zw out.
        case 19u: {
            value = p.a.z + (p.a.w - p.a.z) * clamp((in0[i] - p.a.x) / max(p.a.y - p.a.x, 1e-6), 0.0, 1.0);
        }
        case 20u: {
            value = clamp((in0[i] - in1[i]) * 20.0, 0.0, 1.0);
        }
        case 21u: {
            value = clamp((in1[i] - in0[i]) * 20.0, 0.0, 1.0);
        }
        // Height band: a.x min, a.y max, a.z blend.
        case 22u: {
            value = band(in0[i], p.a.x, p.a.y, max(p.a.z, 1e-6));
        }
        // Box blur along X, then along Z: count is the radius.
        case 23u: {
            let r = i32(p.count);
            var sum = 0.0;
            for (var k = -r; k <= r; k++) {
                sum += read0(x + k, z);
            }
            value = sum / f32(2 * r + 1);
        }
        case 24u: {
            let r = i32(p.count);
            var sum = 0.0;
            for (var k = -r; k <= r; k++) {
                sum += read0(x, z + k);
            }
            value = sum / f32(2 * r + 1);
        }
        // Slope band: a.x min, a.y max, a.z blend, in degrees.
        case 25u: {
            value = band(slope_at(x, z), p.a.x, p.a.y, max(p.a.z, 1e-3));
        }
        // Curvature.
        case 26u: {
            let here = read0(x, z);
            let laplacian = read0(x + 1, z) + read0(x - 1, z) + read0(x, z + 1) + read0(x, z - 1) - 4.0 * here;
            value = clamp(-laplacian * p.range / (p.spacing * p.spacing) * 2.0, -1.0, 1.0);
        }
        // Domain warp: a.x frequency, a.y the push in samples; flag 1 for curl.
        case 27u: {
            let f = p.a.x;
            var push = vec2<f32>(
                perlin(u * f, v * f, p.seed),
                perlin(u * f + 31.7, v * f + 17.3, p.seed),
            );
            if p.flag == 1u {
                push = curl(u * f, v * f, p.seed);
            }
            let moved = clamp(push, vec2<f32>(-1.0), vec2<f32>(1.0)) * p.a.y;
            let whole = floor(moved);
            let t = moved - whole;
            let sx = x + i32(whole.x);
            let sz = z + i32(whole.y);
            let a = read0(sx, sz);
            let b = read0(sx + 1, sz);
            let c = read0(sx, sz + 1);
            let d = read0(sx + 1, sz + 1);
            let top = a + (b - a) * t.x;
            let bottom = c + (d - c) * t.x;
            value = top + (bottom - top) * t.y;
        }
        // River carve: a.x threshold, a.y depth; in0 the height, in1 the flow.
        case 28u: {
            value = in0[i] - p.a.y * clamp((in1[i] - p.a.x) / max(1.0 - p.a.x, 1e-3), 0.0, 1.0);
        }
        default: {
            value = in0[i];
        }
    }
    out[i] = value;
}
