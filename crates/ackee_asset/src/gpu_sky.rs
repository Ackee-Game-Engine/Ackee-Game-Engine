//! The sky cook's heavy passes on the GPU (Phase 57c), each held to the CPU's within a stated
//! tolerance, through `ackee_gpu_jobs`:
//!
//! - **The GGX prefilter** of the specular cube ([`prefilter_on`]), the CPU's algorithm
//!   ([`crate::environment::prefilter`]) sample for sample: the same Hammersley points, the
//!   same footprint-matched mip, the same bilinear reads. GPU `sin`, `cos`, `log2` and `sqrt`
//!   are not correctly rounded, so a texel differs by a few parts in a million of the sky's
//!   brightest value ([`SPECULAR_TOLERANCE`]).
//! - **The SH projection** of irradiance ([`irradiance_on`]): one invocation sums a row of a
//!   face in the CPU's order, and the rows are summed on the CPU in order, so the result is the
//!   same however the job is split ([`SH_TOLERANCE`]).
//! - **Measuring an HDRI** (Phase 50a's upper-hemisphere integral and 50b's sun) for images up
//!   to 16K × 8K ([`HdriPasses`]): the image is streamed in bands of rows, never resident whole
//!   (a 16K image is 1.6 GB of floats), and each band's work is split into one item per 256
//!   texels of a row. The median luminance the sun's threshold is drawn from is found exactly,
//!   by two histograms of its bits; sums are per item in texel order, then summed on the CPU in
//!   item order. The extracted sun is held to the CPU's direction within
//!   [`SUN_DIRECTION_TOLERANCE_DEGREES`].

use ackee_gpu_jobs::{Binding, GpuJobs, KERNEL_PRELUDE};
use glam::{Quat, Vec3};

use crate::environment::{CubeMap, EnvironmentSettings, HdrImage};

/// How far a prefiltered specular texel may be from the CPU's, as a fraction of the brightest
/// texel of the sky it was filtered from: measured on an RTX 4070 at about 1e-5, with a margin.
pub const SPECULAR_TOLERANCE: f64 = 1e-4;

/// The texels of a mip (one in a hundred, and at least one) that may be further off, within
/// [`SPECULAR_SEAM_TOLERANCE`]: those at a face's corner, where a GGX sample that falls on a
/// cube's seam reads one face on the CPU and the other on the GPU, and the two faces' clamped
/// bilinear reads differ. The studio HDRI, whose lights are small and bright, had one such
/// texel in its 32 and 8 mips, 0.3% and 0.95% of its brightest value.
pub const SPECULAR_SEAM_FRACTION: f64 = 0.01;

/// How far those seam texels may be, as a fraction of the sky's brightest texel.
pub const SPECULAR_SEAM_TOLERANCE: f64 = 0.02;

/// How far an irradiance coefficient may be from the CPU's, as a fraction of the largest
/// coefficient (an HDRI's coefficients run to thousands, where a float's own step is 1e-4).
pub const SH_TOLERANCE: f64 = 1e-4;

/// How far the GPU's extracted sun may point from the CPU's.
pub const SUN_DIRECTION_TOLERANCE_DEGREES: f32 = 0.05;

/// How far the GPU's sun illuminance and exposure scale may be from the CPU's, relatively: the
/// CPU sums a 16K image's 134 million texels into one float in order, and the GPU in rows.
pub const SUM_TOLERANCE: f64 = 2e-3;

/// The cube-map helpers both kernels use: wgpu's face order, the CPU's face coordinates and
/// its clamped bilinear read of a level of a chain stored as RGB floats.
const CUBE_WGSL: &str = r#"
fn face_direction(face: u32, u: f32, v: f32) -> vec3<f32> {
    switch face {
        case 0u: { return vec3<f32>(1.0, -v, -u); }
        case 1u: { return vec3<f32>(-1.0, -v, u); }
        case 2u: { return vec3<f32>(u, 1.0, v); }
        case 3u: { return vec3<f32>(u, -1.0, -v); }
        case 4u: { return vec3<f32>(u, -v, 1.0); }
        default: { return vec3<f32>(-u, -v, -1.0); }
    }
}

fn normalized(v: vec3<f32>) -> vec3<f32> {
    return v * (1.0 / sqrt(dot(v, v)));
}

// The face and coordinates (-1..=1, v down) a direction points at, as the CPU picks them.
fn face_coordinates(d: vec3<f32>) -> vec3<f32> {
    let a = abs(d);
    if (a.x >= a.y && a.x >= a.z) {
        if (d.x > 0.0) { return vec3<f32>(0.0, -d.z / a.x, -d.y / a.x); }
        return vec3<f32>(1.0, d.z / a.x, -d.y / a.x);
    } else if (a.y >= a.z) {
        if (d.y > 0.0) { return vec3<f32>(2.0, d.x / a.y, d.z / a.y); }
        return vec3<f32>(3.0, d.x / a.y, -d.z / a.y);
    } else if (d.z > 0.0) {
        return vec3<f32>(4.0, d.x / a.z, -d.y / a.z);
    }
    return vec3<f32>(5.0, -d.x / a.z, -d.y / a.z);
}

fn texel_coordinates(size: u32, x: u32, y: u32) -> vec2<f32> {
    return vec2<f32>(
        2.0 * (f32(x) + 0.5) / f32(size) - 1.0,
        2.0 * (f32(y) + 0.5) / f32(size) - 1.0,
    );
}

fn texel_solid_angle(size: u32, u: f32, v: f32) -> f32 {
    let texel = 2.0 / f32(size);
    return texel * texel / pow(1.0 + u * u + v * v, 1.5);
}

// glam's lerp: a * (1 - t) + b * t.
fn mix3(a: vec3<f32>, b: vec3<f32>, t: f32) -> vec3<f32> {
    return a * (1.0 - t) + b * t;
}
"#;

/// A chain of cube maps as one array of RGB floats, and where each level starts (in texels)
/// and how large it is.
fn flatten_chain(chain: &[CubeMap]) -> (Vec<f32>, Vec<[u32; 2]>) {
    let mut texels = Vec::new();
    let mut levels = Vec::new();
    for level in chain {
        levels.push([(texels.len() / 3) as u32, level.size]);
        texels.extend(level.texels.iter().flatten());
    }
    (texels, levels)
}

fn prefilter_kernel() -> String {
    format!(
        "{KERNEL_PRELUDE}
struct Params {{ specular_size: u32, mips: u32, samples: u32, levels: u32, texel_solid_angle: f32, p0: u32, p1: u32, p2: u32 }}
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var<storage, read> chain: array<f32>;
@group(0) @binding(3) var<storage, read> level_info: array<vec2<u32>>;
@group(0) @binding(4) var<storage, read> out_info: array<vec4<u32>>;
@group(0) @binding(5) var<storage, read_write> out: array<f32>;
{CUBE_WGSL}
const PI: f32 = 3.14159265358979323846;

fn texel(level: u32, face: u32, x: u32, y: u32) -> vec3<f32> {{
    let info = level_info[level];
    let i = info.x + face * info.y * info.y + y * info.y + x;
    return vec3<f32>(chain[3u * i], chain[3u * i + 1u], chain[3u * i + 2u]);
}}

fn sample_level(level: u32, d: vec3<f32>) -> vec3<f32> {{
    let fc = face_coordinates(d);
    let face = u32(fc.x);
    let size = level_info[level].y;
    let top_index = f32(size - 1u);
    let x = clamp((fc.y + 1.0) * 0.5 * f32(size) - 0.5, 0.0, top_index);
    let y = clamp((fc.z + 1.0) * 0.5 * f32(size) - 0.5, 0.0, top_index);
    let x0 = u32(floor(x));
    let y0 = u32(floor(y));
    let x1 = min(x0 + 1u, size - 1u);
    let y1 = min(y0 + 1u, size - 1u);
    let fx = x - f32(x0);
    let fy = y - f32(y0);
    let top = mix3(texel(level, face, x0, y0), texel(level, face, x1, y0), fx);
    let bottom = mix3(texel(level, face, x0, y1), texel(level, face, x1, y1), fx);
    return mix3(top, bottom, fy);
}}

fn sample_chain(d: vec3<f32>, lod_in: f32) -> vec3<f32> {{
    let lod = clamp(lod_in, 0.0, f32(p.levels - 1u));
    let low = u32(floor(lod));
    let t = lod - floor(lod);
    let high = min(low + 1u, p.levels - 1u);
    return mix3(sample_level(low, d), sample_level(high, d), t);
}}

fn importance_sample_ggx(xi: vec2<f32>, n: vec3<f32>, roughness: f32) -> vec3<f32> {{
    let a = roughness * roughness;
    let phi = 2.0 * PI * xi.x;
    let cos_theta = sqrt((1.0 - xi.y) / (1.0 + (a * a - 1.0) * xi.y));
    let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
    let h = vec3<f32>(sin_theta * cos(phi), sin_theta * sin(phi), cos_theta);
    var up = vec3<f32>(0.0, 0.0, 1.0);
    if (abs(n.z) >= 0.999) {{ up = vec3<f32>(1.0, 0.0, 0.0); }}
    let tangent = normalized(cross(up, n));
    let bitangent = cross(n, tangent);
    return normalized(tangent * h.x + bitangent * h.y + n * h.z);
}}

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {{
    let a = roughness * roughness;
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let item = slice.offset + id.x;
    if (item >= slice.count) {{ return; }}
    // Which output mip, face and texel.
    var mip = 1u;
    for (var m = 2u; m < p.mips; m++) {{
        if (item >= out_info[m].x) {{ mip = m; }}
    }}
    let info = out_info[mip];
    let local = item - info.x;
    let size = info.y;
    let roughness = bitcast<f32>(info.z);
    let face = local / (size * size);
    let y = (local / size) % size;
    let x = local % size;
    let uv = texel_coordinates(size, x, y);
    let n = normalized(face_direction(face, uv.x, uv.y));
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < p.samples; i++) {{
        let xi = vec2<f32>(f32(i) / f32(p.samples), f32(reverseBits(i)) * (1.0 / 4294967296.0));
        let h = importance_sample_ggx(xi, n, roughness);
        let v_dot_h = dot(n, h);
        let l = h * (2.0 * v_dot_h) - n;
        let n_dot_l = dot(n, l);
        if (n_dot_l > 0.0) {{
            let pdf = distribution_ggx(max(dot(n, h), 0.0), roughness) * 0.25;
            let sample_solid_angle = 1.0 / (f32(p.samples) * pdf + 1e-4);
            let lod = 0.5 * log2(sample_solid_angle / p.texel_solid_angle) + 1.0;
            sum += sample_chain(l, lod) * n_dot_l;
            weight += n_dot_l;
        }}
    }}
    var result = sample_chain(n, 0.0);
    if (weight > 0.0) {{ result = sum / weight; }}
    out[3u * item] = result.x;
    out[3u * item + 1u] = result.y;
    out[3u * item + 2u] = result.z;
}}"
    )
}

/// [`crate::environment::prefilter`] on the GPU: the specular cube's mips from a source chain.
/// Mip 0 (the sky itself, read at its own texel centres) is the CPU's; every rougher mip is
/// the GPU's, all of them in one job.
pub fn prefilter_on(
    jobs: &mut GpuJobs,
    source: &[CubeMap],
    settings: EnvironmentSettings,
) -> Result<Vec<CubeMap>, String> {
    let mips = settings.specular_mips.max(1);
    let mut cpu_first = crate::environment::prefilter(
        source,
        EnvironmentSettings {
            specular_mips: 1,
            ..settings
        },
    );
    if mips == 1 {
        return Ok(cpu_first);
    }
    // Where each rougher mip's texels start among the job's items (index 0 unused), and its
    // size and roughness.
    let mut out_info = vec![[0u32; 4]];
    let mut items = 0u32;
    for mip in 1..mips {
        let size = (settings.specular_size >> mip).max(1);
        let roughness = mip as f32 / (mips - 1).max(1) as f32;
        out_info.push([items, size, roughness.to_bits(), 0]);
        items += 6 * size * size;
    }
    let (chain, levels) = flatten_chain(source);
    let texel_solid_angle = 4.0 * std::f32::consts::PI
        / (6.0 * (settings.specular_size * settings.specular_size) as f32);
    let params: [u32; 8] = [
        settings.specular_size,
        mips,
        settings.samples,
        levels.len() as u32,
        texel_solid_angle.to_bits(),
        0,
        0,
        0,
    ];
    let mut out = jobs.run_kernel(
        "GGX prefilter",
        &prefilter_kernel(),
        items,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&chain)),
            Binding::Read(bytemuck::cast_slice(&levels)),
            Binding::Read(bytemuck::cast_slice(&out_info)),
            Binding::Output(u64::from(items) * 12),
        ],
    )?;
    let values: Vec<f32> = bytemuck::pod_collect_to_vec(&out.remove(0));
    let mut mips_out = vec![cpu_first.remove(0)];
    for info in &out_info[1..] {
        let (start, size) = (info[0] as usize, info[1] as usize);
        let texels = (start..start + 6 * size * size)
            .map(|i| [values[3 * i], values[3 * i + 1], values[3 * i + 2]])
            .collect();
        mips_out.push(CubeMap {
            size: size as u32,
            texels,
        });
    }
    Ok(mips_out)
}

fn irradiance_kernel() -> String {
    format!(
        "{KERNEL_PRELUDE}
struct Params {{ size: u32, p0: u32, p1: u32, p2: u32 }}
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var<storage, read> cube: array<f32>;
@group(0) @binding(3) var<storage, read_write> out: array<f32>;
{CUBE_WGSL}

fn sh_basis(d: vec3<f32>, i: u32) -> f32 {{
    switch i {{
        case 0u: {{ return 0.282095; }}
        case 1u: {{ return 0.488603 * d.y; }}
        case 2u: {{ return 0.488603 * d.z; }}
        case 3u: {{ return 0.488603 * d.x; }}
        case 4u: {{ return 1.092548 * d.x * d.y; }}
        case 5u: {{ return 1.092548 * d.y * d.z; }}
        case 6u: {{ return 0.315392 * (3.0 * d.z * d.z - 1.0); }}
        case 7u: {{ return 1.092548 * d.x * d.z; }}
        default: {{ return 0.546274 * (d.x * d.x - d.y * d.y); }}
    }}
}}

// One row of one face, summed in the CPU's order: 27 coefficients, then the solid angle.
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let row = slice.offset + id.x;
    if (row >= slice.count) {{ return; }}
    let face = row / p.size;
    let y = row % p.size;
    var sums: array<vec3<f32>, 9>;
    var total = 0.0;
    for (var x = 0u; x < p.size; x++) {{
        let uv = texel_coordinates(p.size, x, y);
        let d = normalized(face_direction(face, uv.x, uv.y));
        let solid_angle = texel_solid_angle(p.size, uv.x, uv.y);
        let t = 3u * (face * p.size * p.size + y * p.size + x);
        let radiance = vec3<f32>(cube[t], cube[t + 1u], cube[t + 2u]);
        for (var i = 0u; i < 9u; i++) {{
            sums[i] += radiance * sh_basis(d, i) * solid_angle;
        }}
        total += solid_angle;
    }}
    for (var i = 0u; i < 9u; i++) {{
        out[28u * row + 3u * i] = sums[i].x;
        out[28u * row + 3u * i + 1u] = sums[i].y;
        out[28u * row + 3u * i + 2u] = sums[i].z;
    }}
    out[28u * row + 27u] = total;
}}"
    )
}

/// [`crate::environment::project_irradiance`] on the GPU: each row of each face summed by one
/// invocation, the rows summed here in order.
pub fn irradiance_on(jobs: &mut GpuJobs, source: &[CubeMap]) -> Result<[[f32; 3]; 9], String> {
    let cube = crate::environment::irradiance_source(source);
    let rows = 6 * cube.size;
    let texels: Vec<f32> = cube.texels.iter().flatten().copied().collect();
    let params = [cube.size, 0, 0, 0];
    let mut out = jobs.run_kernel(
        "SH projection",
        &irradiance_kernel(),
        rows,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&texels)),
            Binding::Output(u64::from(rows) * 28 * 4),
        ],
    )?;
    let values: Vec<f32> = bytemuck::pod_collect_to_vec(&out.remove(0));
    let mut coefficients = [Vec3::ZERO; 9];
    let mut total = 0.0f32;
    for row in values.as_chunks::<28>().0 {
        for (i, c) in coefficients.iter_mut().enumerate() {
            *c += Vec3::new(row[3 * i], row[3 * i + 1], row[3 * i + 2]);
        }
        total += row[27];
    }
    Ok(crate::environment::irradiance_from(coefficients, total))
}

/// Texels of a row one measuring item covers.
const HDRI_CHUNK: u32 = 256;

/// The measuring passes over an HDRI, as the sky cook's `measure` makes them on the CPU.
const HDRI_WGSL: &str = r#"
struct Params {
    width: u32, row0: u32, rows: u32, chunks: u32,
    pass_: u32, bin: u32, has_sun: u32, p0: u32,
    level: f32, radius: f32, saturation: f32, p1: f32,
    tint: vec4<f32>,
    sun: vec4<f32>,
    rotation: vec4<f32>,
}
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var<storage, read> rgb: array<f32>;
// Per row of the band: cos and sin of its latitude, and a texel's solid angle there.
@group(0) @binding(3) var<storage, read> rows: array<f32>;
// Per column: sin and cos of its longitude.
@group(0) @binding(4) var<storage, read> columns: array<vec2<f32>>;
@group(0) @binding(5) var<storage, read_write> partials: array<f32>;
@group(0) @binding(6) var<storage, read_write> histogram: array<atomic<u32>>;

const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn luminance(c: vec3<f32>) -> f32 { return dot(c, LUMA); }

// glam's quaternion rotation of a vector.
fn rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let b = q.xyz;
    let b2 = dot(b, b);
    return v * (q.w * q.w - b2) + b * (dot(v, b) * 2.0) + cross(b, v) * (q.w * 2.0);
}

// The asset's saturation, then its tint: the radiance the cook measures.
fn coloured(c: vec3<f32>) -> vec3<f32> {
    let grey = luminance(c);
    let saturated = max(vec3<f32>(grey) + (c - vec3<f32>(grey)) * p.saturation, vec3<f32>(0.0));
    return saturated * p.tint.xyz;
}

// A float's bits as a key that sorts as the float does (`f32::total_cmp`).
fn key(v: f32) -> u32 {
    let b = bitcast<u32>(v);
    if ((b & 0x80000000u) != 0u) { return ~b; }
    return b | 0x80000000u;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let item = slice.offset + id.x;
    if (item >= slice.count) { return; }
    let row = item / p.chunks;
    let x0 = (item % p.chunks) * 256u;
    let x1 = min(x0 + 256u, p.width);
    let clat = rows[3u * row];
    let slat = rows[3u * row + 1u];
    let solid_angle = rows[3u * row + 2u];
    var peak = 0.0;
    var energy = vec3<f32>(0.0);
    var weighted = vec3<f32>(0.0);
    var nearest = 2.0;
    var sky = 0.0;
    for (var x = x0; x < x1; x++) {
        let t = 3u * (row * p.width + x);
        let c = coloured(vec3<f32>(rgb[t], rgb[t + 1u], rgb[t + 2u]));
        let l = luminance(c);
        switch p.pass_ {
            case 0u: {
                peak = max(peak, l);
                atomicAdd(&histogram[key(l) >> 16u], 1u);
            }
            case 1u: {
                let k = key(l);
                if ((k >> 16u) == p.bin) { atomicAdd(&histogram[k & 0xffffu], 1u); }
            }
            default: {
                let lon = columns[x];
                let n = vec3<f32>(clat * lon.x, slat, -(clat * lon.y));
                let d = rotate(p.rotation, n);
                if (p.pass_ == 2u) {
                    if (l > p.level) {
                        let above = c * ((l - p.level) / l) * solid_angle;
                        energy += above;
                        weighted += d * luminance(above);
                    }
                } else if (p.pass_ == 3u) {
                    if (l > p.level) { nearest = min(nearest, dot(d, p.sun.xyz)); }
                } else {
                    var lit = c;
                    if (p.has_sun == 1u && l > p.level
                        && acos(clamp(dot(d, p.sun.xyz), -1.0, 1.0)) <= p.radius) {
                        lit = c * (p.level / l);
                    }
                    sky += luminance(lit) * max(d.y, 0.0) * solid_angle;
                }
            }
        }
    }
    switch p.pass_ {
        case 0u: { partials[item] = peak; }
        case 2u: {
            partials[6u * item] = energy.x;
            partials[6u * item + 1u] = energy.y;
            partials[6u * item + 2u] = energy.z;
            partials[6u * item + 3u] = weighted.x;
            partials[6u * item + 4u] = weighted.y;
            partials[6u * item + 5u] = weighted.z;
        }
        case 3u: { partials[item] = nearest; }
        case 4u: { partials[item] = sky; }
        default: {}
    }
}
"#;

/// The texel statistics the sky cook measures an equirectangular HDRI by, on the GPU: its
/// texels as the cook sees them (turned into the sky's frame by `rotation`, saturated and
/// tinted), streamed in bands of rows.
pub struct HdriPasses<'a> {
    image: &'a HdrImage,
    rotation: Quat,
    saturation: f32,
    tint: Vec3,
    /// Per row: cos and sin of its latitude and a texel's solid angle there, as the CPU
    /// computes them.
    rows: Vec<f32>,
    /// Per column: sin and cos of its longitude.
    columns: Vec<[f32; 2]>,
    /// The most rows a band has, instead of what a quarter-gigabyte buffer holds (the tests').
    band_rows: Option<u32>,
    /// The image's bands on the device, uploaded by the first pass where they fit.
    resident: std::cell::RefCell<Option<Vec<wgpu::Buffer>>>,
}

/// The most of an HDRI kept on the device between its measuring passes: an 8K image (400 MB of
/// floats) stays, and a 16K one (1.6 GB) is streamed again for each pass, so the tools stay
/// inside an 8 GB card beside an editor.
pub const RESIDENT_BUDGET: u64 = 1 << 30;

impl std::fmt::Debug for HdriPasses<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HdriPasses")
            .field("image", &self.image)
            .finish_non_exhaustive()
    }
}

/// What one pass returns from a band: its items' partials and its histogram.
struct BandOut {
    partials: Vec<f32>,
    histogram: Vec<u32>,
}

impl<'a> HdriPasses<'a> {
    /// `rotation` takes a direction of the image into the sky's frame (the inverse of the
    /// asset's turn).
    pub fn new(image: &'a HdrImage, rotation: Quat, saturation: f32, tint: Vec3) -> Self {
        use std::f32::consts::PI;
        let (w, h) = (image.width, image.height);
        let (dl, dp) = (2.0 * PI / w as f32, PI / h as f32);
        let rows = (0..h)
            .flat_map(|y| {
                let latitude = (0.5 - (y as f32 + 0.5) / h as f32) * PI;
                [latitude.cos(), latitude.sin(), latitude.cos() * dl * dp]
            })
            .collect();
        let columns = (0..w)
            .map(|x| {
                let longitude = ((x as f32 + 0.5) / w as f32 - 0.5) * 2.0 * PI;
                [longitude.sin(), longitude.cos()]
            })
            .collect();
        Self {
            image,
            rotation,
            saturation,
            tint,
            rows,
            columns,
            band_rows: None,
            resident: Default::default(),
        }
    }

    /// Streams the image in bands of at most `rows` rows. For the tests: the results are the
    /// same however the image is cut.
    #[doc(hidden)]
    pub fn with_band_rows(mut self, rows: u32) -> Self {
        self.band_rows = Some(rows.max(1));
        self
    }

    /// The rows each band has: as many as a quarter-gigabyte buffer (or the device's largest)
    /// holds, or the tests' own.
    fn band_rows(&self, jobs: &GpuJobs) -> u32 {
        let row_bytes = u64::from(self.image.width) * 12;
        let budget = jobs.largest_storage_buffer().min(256 << 20);
        let rows = (budget / row_bytes).clamp(1, u64::from(self.image.height)) as u32;
        self.band_rows.map_or(rows, |asked| asked.min(rows))
    }

    /// Uploads the image's bands to stay on the device for every pass, where the whole image
    /// fits in [`RESIDENT_BUDGET`]; a larger one is streamed again for each pass.
    fn keep_resident(&self, jobs: &GpuJobs) -> Result<(), String> {
        let bytes = self.image.rgb.len() as u64 * 12;
        if bytes > RESIDENT_BUDGET || self.resident.borrow().is_some() {
            return Ok(());
        }
        let (w, h) = (self.image.width, self.image.height);
        let band_rows = self.band_rows(jobs);
        let mut bands = Vec::new();
        let mut row0 = 0;
        while row0 < h {
            let rows = band_rows.min(h - row0);
            let texels = &self.image.rgb[(row0 * w) as usize..((row0 + rows) * w) as usize];
            bands.push(jobs.upload("an HDRI band", bytemuck::cast_slice(texels))?);
            row0 += rows;
        }
        *self.resident.borrow_mut() = Some(bands);
        Ok(())
    }

    /// Runs one pass over every band, `each` given each band's outputs in order.
    fn pass(
        &self,
        jobs: &mut GpuJobs,
        pass: u32,
        extra: Extra,
        mut each: impl FnMut(BandOut),
    ) -> Result<(), String> {
        self.keep_resident(jobs)?;
        let resident = self.resident.borrow();
        let (w, h) = (self.image.width, self.image.height);
        let chunks = w.div_ceil(HDRI_CHUNK);
        let band_rows = self.band_rows(jobs);
        let mut row0 = 0;
        while row0 < h {
            let rows = band_rows.min(h - row0);
            let texels = &self.image.rgb[(row0 * w) as usize..((row0 + rows) * w) as usize];
            let band = match resident.as_ref() {
                Some(bands) => Binding::Resident(&bands[(row0 / band_rows) as usize]),
                None => Binding::Read(bytemuck::cast_slice(texels)),
            };
            let mut params = [0u32; 24];
            params[0] = w;
            params[1] = row0;
            params[2] = rows;
            params[3] = chunks;
            params[4] = pass;
            params[5] = extra.bin;
            params[6] = u32::from(extra.sun.is_some());
            params[8] = extra.level.to_bits();
            params[9] = extra.radius.to_bits();
            params[10] = self.saturation.to_bits();
            for (i, v) in self.tint.to_array().into_iter().enumerate() {
                params[12 + i] = v.to_bits();
            }
            for (i, v) in extra
                .sun
                .unwrap_or(Vec3::Y)
                .to_array()
                .into_iter()
                .enumerate()
            {
                params[16 + i] = v.to_bits();
            }
            for (i, v) in self.rotation.to_array().into_iter().enumerate() {
                params[20 + i] = v.to_bits();
            }
            let items = rows * chunks;
            let partials = match pass {
                2 => 6,
                _ => 1,
            };
            let mut out = jobs.run_kernel(
                "HDRI measure",
                &format!("{KERNEL_PRELUDE}{HDRI_WGSL}"),
                items,
                &[
                    Binding::Uniform(bytemuck::cast_slice(&params)),
                    band,
                    Binding::Read(bytemuck::cast_slice(
                        &self.rows[(row0 * 3) as usize..((row0 + rows) * 3) as usize],
                    )),
                    Binding::Read(bytemuck::cast_slice(&self.columns)),
                    Binding::Output(u64::from(items) * partials * 4),
                    Binding::Output(match pass {
                        0 | 1 => 65536 * 4,
                        _ => 4,
                    }),
                ],
            )?;
            let histogram = bytemuck::pod_collect_to_vec(&out.remove(1));
            let partials = bytemuck::pod_collect_to_vec(&out.remove(0));
            each(BandOut {
                partials,
                histogram,
            });
            row0 += rows;
        }
        Ok(())
    }

    /// The brightest luminance and the median one (the element at index `count / 2` of the
    /// luminances sorted as `f32::total_cmp` sorts them, as the CPU takes it), found exactly
    /// by two histograms of the luminance's bits.
    pub fn peak_and_median(&self, jobs: &mut GpuJobs) -> Result<(f32, f32), String> {
        let mut peak = 0.0f32;
        let mut high = vec![0u64; 65536];
        self.pass(jobs, 0, Extra::default(), |band| {
            for v in band.partials {
                peak = peak.max(v);
            }
            for (sum, n) in high.iter_mut().zip(band.histogram) {
                *sum += u64::from(n);
            }
        })?;
        let count: u64 = high.iter().sum();
        let rank = count / 2;
        let (bin, below) = select(&high, rank);
        let mut low = vec![0u64; 65536];
        self.pass(
            jobs,
            1,
            Extra {
                bin: bin as u32,
                ..Extra::default()
            },
            |band| {
                for (sum, n) in low.iter_mut().zip(band.histogram) {
                    *sum += u64::from(n);
                }
            },
        )?;
        let (bits, _) = select(&low, rank - below);
        let key = ((bin as u32) << 16) | bits as u32;
        let median = match key & 0x8000_0000 {
            0 => f32::from_bits(!key),
            _ => f32::from_bits(key & 0x7fff_ffff),
        };
        Ok((peak, median))
    }

    /// The energy above `level` and its luminance-weighted direction, summed over the image.
    pub fn above(&self, jobs: &mut GpuJobs, level: f32) -> Result<(Vec3, Vec3), String> {
        let (mut energy, mut weighted) = (Vec3::ZERO, Vec3::ZERO);
        self.pass(
            jobs,
            2,
            Extra {
                level,
                ..Extra::default()
            },
            |band| {
                for item in band.partials.as_chunks::<6>().0 {
                    energy += Vec3::new(item[0], item[1], item[2]);
                    weighted += Vec3::new(item[3], item[4], item[5]);
                }
            },
        )?;
        Ok((energy, weighted))
    }

    /// The angle from `direction` of the texel above `level` furthest from it, in radians.
    pub fn reach(&self, jobs: &mut GpuJobs, level: f32, direction: Vec3) -> Result<f32, String> {
        let mut nearest = 2.0f32;
        self.pass(
            jobs,
            3,
            Extra {
                level,
                sun: Some(direction),
                ..Extra::default()
            },
            |band| {
                for v in band.partials {
                    nearest = nearest.min(v);
                }
            },
        )?;
        Ok(match nearest > 1.5 {
            true => 0.0,
            false => nearest.clamp(-1.0, 1.0).acos(),
        })
    }

    /// The upper hemisphere's luminance integral (what an upward-facing surface receives),
    /// with the sun's region clamped to `level` where one was found.
    pub fn upper_hemisphere(
        &self,
        jobs: &mut GpuJobs,
        clamp: Option<(f32, Vec3, f32)>,
    ) -> Result<f32, String> {
        let mut sky = 0.0f32;
        let extra = match clamp {
            Some((level, sun, radius)) => Extra {
                level,
                sun: Some(sun),
                radius,
                bin: 0,
            },
            None => Extra::default(),
        };
        self.pass(jobs, 4, extra, |band| {
            for v in band.partials {
                sky += v;
            }
        })?;
        Ok(sky)
    }
}

/// A pass's own parameters.
#[derive(Debug, Clone, Copy, Default)]
struct Extra {
    bin: u32,
    level: f32,
    sun: Option<Vec3>,
    radius: f32,
}

/// The bin of a histogram holding the element of rank `rank` (from zero), and how many
/// elements lie in the bins below it.
fn select(histogram: &[u64], rank: u64) -> (usize, u64) {
    let mut below = 0;
    for (bin, &n) in histogram.iter().enumerate() {
        if below + n > rank {
            return (bin, below);
        }
        below += n;
    }
    (histogram.len() - 1, below)
}

/// The largest difference between two cube chains' texels, as a fraction of `scale`.
pub fn cube_difference(a: &[CubeMap], b: &[CubeMap], scale: f32) -> Result<f64, String> {
    Ok(compare_cubes(a, b, scale)?.0)
}

/// Every texel's largest channel difference as a fraction of `scale`, mip by mip, and the
/// largest of all.
fn compare_cubes(a: &[CubeMap], b: &[CubeMap], scale: f32) -> Result<(f64, Vec<Vec<f64>>), String> {
    if a.len() != b.len() {
        return Err(format!("{} mips against {}", a.len(), b.len()));
    }
    let scale = f64::from(scale.max(f32::MIN_POSITIVE));
    let mut worst = 0.0f64;
    let mut mips = Vec::new();
    for (x, y) in a.iter().zip(b) {
        if x.size != y.size {
            return Err(format!("a {} face against a {} face", x.size, y.size));
        }
        let texels: Vec<f64> = x
            .texels
            .iter()
            .zip(&y.texels)
            .map(|(p, q)| (0..3).fold(0.0f64, |m, c| m.max(f64::from((p[c] - q[c]).abs()))) / scale)
            .collect();
        worst = texels.iter().copied().fold(worst, f64::max);
        mips.push(texels);
    }
    Ok((worst, mips))
}

/// How a specular cube cooked on the GPU compares with the CPU's: the largest difference of
/// all but its seam texels, how many seam texels there were and the largest of those, each
/// as a fraction of the sky's brightest value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpecularDifference {
    pub worst: f64,
    pub seam_texels: usize,
    pub worst_seam: f64,
}

/// Holds a specular cube cooked on the GPU to the CPU's (`reference`): every texel within
/// [`SPECULAR_TOLERANCE`] of the reference's brightest value but for at most
/// [`SPECULAR_SEAM_FRACTION`] of a mip's texels, which must be within
/// [`SPECULAR_SEAM_TOLERANCE`].
pub fn specular_held_to(
    gpu: &[CubeMap],
    reference: &[CubeMap],
) -> Result<SpecularDifference, String> {
    let (_, mips) = compare_cubes(gpu, reference, brightest(reference))?;
    let mut difference = SpecularDifference {
        worst: 0.0,
        seam_texels: 0,
        worst_seam: 0.0,
    };
    for (mip, texels) in mips.iter().enumerate() {
        let allowed = ((texels.len() as f64 * SPECULAR_SEAM_FRACTION) as usize).max(1);
        let mut over = 0;
        for &d in texels {
            if d > SPECULAR_TOLERANCE {
                over += 1;
                difference.worst_seam = difference.worst_seam.max(d);
            } else {
                difference.worst = difference.worst.max(d);
            }
        }
        difference.seam_texels += over;
        if over > allowed || difference.worst_seam > SPECULAR_SEAM_TOLERANCE {
            return Err(format!(
                "specular mip {mip}: {over} texels past {SPECULAR_TOLERANCE:e} of the sky's \
                 brightest (at most {allowed}), the furthest {:e} (at most \
                 {SPECULAR_SEAM_TOLERANCE})",
                difference.worst_seam
            ));
        }
    }
    Ok(difference)
}

/// The largest difference between two sets of SH coefficients, as a fraction of the largest
/// coefficient of `reference`.
pub fn sh_difference(a: &[[f32; 3]; 9], reference: &[[f32; 3]; 9]) -> f64 {
    let largest = reference
        .iter()
        .flatten()
        .fold(0.0f32, |m, v| m.max(v.abs()))
        .max(f32::MIN_POSITIVE);
    let worst = a
        .iter()
        .flatten()
        .zip(reference.iter().flatten())
        .fold(0.0f32, |m, (x, y)| m.max((x - y).abs()));
    f64::from(worst / largest)
}

/// The brightest value in a chain's first level, which a cube difference is measured against.
pub fn brightest(chain: &[CubeMap]) -> f32 {
    chain.first().map_or(0.0, |c| {
        c.texels.iter().flatten().fold(0.0f32, |m, &v| m.max(v))
    })
}
