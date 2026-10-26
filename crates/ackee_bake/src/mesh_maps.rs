//! Baking textures from meshes (Phase 57h): a high-poly mesh's detail onto a low-poly mesh's
//! UVs, by rays against the bake's BVH -- the tool artists reach for in Substance, Marmoset or
//! xNormal, which the GPU makes quick enough to offer in the import dialog.
//!
//! For every texel of the low-poly mesh's UV layout, the low-poly surface there (its
//! position, normal and tangent frame, interpolated over the triangle the texel falls in)
//! sends a ray back along its normal from a cage `ray_distance` out, and the high-poly mesh's
//! surface it meets first within twice that is the texel's. A **cage mesh** can stand in for
//! the pushed-out surface ([`bake_maps_with_cage`]): a copy of the low-poly mesh with the
//! same vertices and triangles, moved out round the high-poly one by hand where a uniform
//! distance would miss it or cross it; each texel's ray then starts at the cage's point with
//! the texel's barycentrics and runs through the low-poly surface's point, as far again
//! beyond it:
//!
//! - **normal**: the high-poly normal there in the low-poly surface's tangent frame (the
//!   tangent-space normal map, X right along U, Y along V, Z out);
//! - **position**: where it met the high-poly mesh, in the mesh's space;
//! - **ambient occlusion**: the share of cosine-weighted rays from there that leave within
//!   `ao_distance` without meeting the mesh again (1 open, 0 enclosed);
//! - **thickness**: the mean distance rays into the mesh travel before leaving it, over
//!   `thickness_distance` (1 thick, 0 a sheet);
//! - **curvature**: the high-poly mesh's mean curvature there, from its vertices' normals
//!   (0.5 flat, above convex, below concave).
//!
//! The CPU is the reference ([`bake_maps`]); [`bake_maps_gpu`] traces the same rays on the GPU
//! in its own floats and is held to it within [`MapTolerance`]. Texels no low-poly triangle
//! covers, and texels whose ray met nothing, are not covered ([`MeshMaps::coverage`]).

use ackee_gpu_jobs::{Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, Task, ToolDevice};
use glam::{Vec2, Vec3};

use crate::bvh::{Bvh, Triangle};
use crate::tracer::Rng;

/// A mesh to bake from or onto: positions, normals, UVs (the low-poly mesh's), and three
/// indices a triangle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BakeMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
}

/// What a bake makes and how hard it looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshMapSettings {
    /// The maps' size in texels.
    pub width: u32,
    pub height: u32,
    /// How far out the cage is from the low-poly surface: rays start this far out along its
    /// normal and look twice as far in.
    pub ray_distance: f32,
    /// Rays a texel for ambient occlusion, and how far one may go before it counts as open.
    pub ao_rays: u32,
    pub ao_distance: f32,
    /// Rays a texel for thickness, and the distance that counts as fully thick.
    pub thickness_rays: u32,
    pub thickness_distance: f32,
    /// Seeds the rays' per-texel rotations.
    pub seed: u64,
}

impl Default for MeshMapSettings {
    fn default() -> Self {
        Self {
            width: 512,
            height: 512,
            ray_distance: 0.05,
            ao_rays: 32,
            ao_distance: 0.5,
            thickness_rays: 16,
            thickness_distance: 0.5,
            seed: 0x00ac_ee57,
        }
    }
}

/// The baked maps, row by row from the top (V = 0), X fastest.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshMaps {
    pub width: u32,
    pub height: u32,
    /// Whether a texel was baked: a low-poly triangle covers it and its ray met the mesh.
    pub coverage: Vec<bool>,
    /// Tangent-space normals, unit length.
    pub normal: Vec<[f32; 3]>,
    pub position: Vec<[f32; 3]>,
    pub ao: Vec<f32>,
    pub thickness: Vec<f32>,
    pub curvature: Vec<f32>,
}

impl MeshMaps {
    fn empty(width: u32, height: u32) -> Self {
        let count = (width * height) as usize;
        Self {
            width,
            height,
            coverage: vec![false; count],
            normal: vec![[0.0, 0.0, 1.0]; count],
            position: vec![[0.0; 3]; count],
            ao: vec![1.0; count],
            thickness: vec![0.0; count],
            curvature: vec![0.5; count],
        }
    }

    /// The tangent-space normal map as eight-bit RGBA (each component `0.5 + 0.5·n`), the way
    /// an imported normal map is stored; uncovered texels are flat.
    pub fn normal_rgba8(&self) -> Vec<u8> {
        self.normal
            .iter()
            .flat_map(|n| {
                let byte = |v: f32| ((v * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                [byte(n[0]), byte(n[1]), byte(n[2]), 255]
            })
            .collect()
    }

    /// A single-channel map (ambient occlusion, thickness or curvature) as eight-bit grey.
    pub fn grey_rgba8(values: &[f32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|&v| {
                let byte = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                [byte, byte, byte, 255]
            })
            .collect()
    }
}

/// One texel the low-poly mesh covers: where it is on the surface and the surface's frame
/// there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TexelSample {
    pub texel: u32,
    pub position: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
    pub bitangent: Vec3,
    /// The cage's point with the same barycentrics, where a cage mesh was given.
    pub cage: Option<Vec3>,
}

impl TexelSample {
    /// The texel's ray: where it starts, which way it goes and how far it looks. From the
    /// cage's point through the surface's and as far again beyond, or from `ray_distance` out
    /// along the normal and twice that far in.
    pub fn ray(&self, ray_distance: f32) -> (Vec3, Vec3, f32) {
        if let Some(cage) = self.cage {
            let through = self.position - cage;
            let length = through.length();
            if length > 1e-6 {
                return (cage, through / length, 2.0 * length);
            }
        }
        (
            self.position + self.normal * ray_distance,
            -self.normal,
            2.0 * ray_distance,
        )
    }
}

/// The texels the low-poly mesh covers in UV space, each with its surface point and tangent
/// frame: a texel's centre inside a triangle (the first such triangle in index order) is that
/// triangle's. The tangent frame is each triangle's own, from its UV gradients.
pub fn texel_samples(low: &BakeMesh, width: u32, height: u32) -> Vec<TexelSample> {
    texel_samples_with(low, None, width, height)
}

/// The same, each texel with the cage's point at its barycentrics: the cage has the low-poly
/// mesh's vertices and triangles (an error says how it does not).
pub fn texel_samples_with_cage(
    low: &BakeMesh,
    cage: &BakeMesh,
    width: u32,
    height: u32,
) -> Result<Vec<TexelSample>, String> {
    if cage.positions.len() != low.positions.len() || cage.indices != low.indices {
        return Err(format!(
            "the cage has {} vertices and {} triangles, and the low-poly mesh {} and {}: a \
             cage is the low-poly mesh moved out, the same vertices and triangles",
            cage.positions.len(),
            cage.indices.len() / 3,
            low.positions.len(),
            low.indices.len() / 3
        ));
    }
    Ok(texel_samples_with(low, Some(cage), width, height))
}

fn texel_samples_with(
    low: &BakeMesh,
    cage: Option<&BakeMesh>,
    width: u32,
    height: u32,
) -> Vec<TexelSample> {
    let mut owner: Vec<Option<(usize, f32, f32)>> = vec![None; (width * height) as usize];
    for t in 0..low.indices.len() / 3 {
        let [i0, i1, i2] = [0, 1, 2].map(|k| low.indices[3 * t + k] as usize);
        let uv = [low.uvs[i0], low.uvs[i1], low.uvs[i2]];
        let to_texel = |p: Vec2| Vec2::new(p.x * width as f32, p.y * height as f32);
        let [a, b, c] = uv.map(to_texel);
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1e-12 {
            continue;
        }
        let min = a.min(b).min(c);
        let max = a.max(b).max(c);
        let x0 = (min.x.floor() as i64).max(0);
        let y0 = (min.y.floor() as i64).max(0);
        let x1 = (max.x.ceil() as i64).min(i64::from(width) - 1);
        let y1 = (max.y.ceil() as i64).min(i64::from(height) - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                // Barycentrics of the texel's centre; inside, edges included.
                let w1 = (p - a).perp_dot(c - a) / area;
                let w2 = (b - a).perp_dot(p - a) / area;
                let w0 = 1.0 - w1 - w2;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let slot = &mut owner[(y as u32 * width + x as u32) as usize];
                if slot.is_none() {
                    *slot = Some((t, w1, w2));
                }
            }
        }
    }
    owner
        .iter()
        .enumerate()
        .filter_map(|(texel, slot)| {
            let (t, w1, w2) = (*slot)?;
            let [i0, i1, i2] = [0, 1, 2].map(|k| low.indices[3 * t + k] as usize);
            let w0 = 1.0 - w1 - w2;
            let position = low.positions[i0] * w0 + low.positions[i1] * w1 + low.positions[i2] * w2;
            let normal = (low.normals[i0] * w0 + low.normals[i1] * w1 + low.normals[i2] * w2)
                .normalize_or(Vec3::Z);
            // The triangle's tangent and bitangent from its UV gradients, made orthonormal
            // against the normal.
            let (e1, e2) = (
                low.positions[i1] - low.positions[i0],
                low.positions[i2] - low.positions[i0],
            );
            let (d1, d2) = (low.uvs[i1] - low.uvs[i0], low.uvs[i2] - low.uvs[i0]);
            let r = d1.perp_dot(d2);
            let raw_t = (e1 * d2.y - e2 * d1.y) / r;
            let raw_b = (e2 * d1.x - e1 * d2.x) / r;
            let tangent = (raw_t - normal * normal.dot(raw_t)).normalize_or(Vec3::X);
            let sign = if normal.cross(tangent).dot(raw_b) < 0.0 {
                -1.0
            } else {
                1.0
            };
            let bitangent = normal.cross(tangent) * sign;
            let cage = cage.map(|cage| {
                cage.positions[i0] * w0 + cage.positions[i1] * w1 + cage.positions[i2] * w2
            });
            Some(TexelSample {
                texel: texel as u32,
                position,
                normal,
                tangent,
                bitangent,
                cage,
            })
        })
        .collect()
}

/// The high-poly mesh as the bake traces it: its BVH (each triangle's `material` its index)
/// and each vertex's normal and curvature.
#[derive(Debug, Clone)]
pub struct HighPoly {
    pub bvh: Bvh,
    pub normals: Vec<Vec3>,
    pub curvature: Vec<f32>,
    pub indices: Vec<u32>,
}

impl HighPoly {
    pub fn new(mesh: &BakeMesh) -> Self {
        let triangles = (0..mesh.indices.len() / 3)
            .map(|t| Triangle {
                a: mesh.positions[mesh.indices[3 * t] as usize],
                b: mesh.positions[mesh.indices[3 * t + 1] as usize],
                c: mesh.positions[mesh.indices[3 * t + 2] as usize],
                material: t as u32,
            })
            .collect();
        Self {
            bvh: Bvh::new(triangles),
            normals: mesh
                .normals
                .iter()
                .map(|n| n.normalize_or(Vec3::Y))
                .collect(),
            curvature: vertex_curvature(mesh),
            indices: mesh.indices.clone(),
        }
    }

    /// The normal and curvature at barycentrics `(u, v)` of triangle `t` (by its index).
    fn shade(&self, t: usize, u: f32, v: f32) -> (Vec3, f32) {
        let [i0, i1, i2] = [0, 1, 2].map(|k| self.indices[3 * t + k] as usize);
        let w = 1.0 - u - v;
        let normal = (self.normals[i0] * w + self.normals[i1] * u + self.normals[i2] * v)
            .normalize_or(Vec3::Y);
        let curvature = self.curvature[i0] * w + self.curvature[i1] * u + self.curvature[i2] * v;
        (normal, curvature)
    }
}

/// Each vertex's mean curvature, mapped so 0.5 is flat: the mean over its edges of how fast
/// the normal turns along each, `(n_j - n_i)·(p_j - p_i) / |p_j - p_i|²`, positive where the
/// surface bends away (convex), scaled by the edge lengths' mean so it does not depend on the
/// mesh's size.
fn vertex_curvature(mesh: &BakeMesh) -> Vec<f32> {
    let count = mesh.positions.len();
    let mut sum = vec![0.0f32; count];
    let mut length = vec![0.0f32; count];
    let mut edges = vec![0u32; count];
    for t in 0..mesh.indices.len() / 3 {
        for k in 0..3 {
            let (i, j) = (
                mesh.indices[3 * t + k] as usize,
                mesh.indices[3 * t + (k + 1) % 3] as usize,
            );
            let d = mesh.positions[j] - mesh.positions[i];
            let len2 = d.length_squared();
            if len2 <= 0.0 {
                continue;
            }
            let turn = (mesh.normals[j] - mesh.normals[i]).dot(d) / len2;
            for (a, s) in [(i, turn), (j, turn)] {
                sum[a] += s;
                length[a] += len2.sqrt();
                edges[a] += 1;
            }
        }
    }
    (0..count)
        .map(|v| match edges[v] {
            0 => 0.5,
            n => {
                let mean_turn = sum[v] / n as f32;
                let mean_length = length[v] / n as f32;
                (0.5 + 0.5 * (mean_turn * mean_length * 4.0)).clamp(0.0, 1.0)
            }
        })
        .collect()
}

/// A direction about `normal`, cosine-weighted, from `(u, v)` in the unit square: Duff et
/// al.'s orthonormal basis, as the kernel builds it.
fn cosine_about(normal: Vec3, u: f32, v: f32) -> Vec3 {
    let s = if normal.z >= 0.0 { 1.0 } else { -1.0 };
    let a = -1.0 / (s + normal.z);
    let b = normal.x * normal.y * a;
    let tangent = Vec3::new(1.0 + s * normal.x * normal.x * a, s * b, -s * normal.x);
    let bitangent = Vec3::new(b, s + normal.y * normal.y * a, -normal.y);
    let r = u.sqrt();
    let phi = std::f32::consts::TAU * v;
    (tangent * (r * phi.cos()) + bitangent * (r * phi.sin()) + normal * (1.0 - u).max(0.0).sqrt())
        .normalize_or(normal)
}

/// A texel's rotation of the shared ray pattern: two numbers in `[0, 1)` from its seeded
/// stream.
fn texel_offsets(seed: u64, texel: u32) -> (f32, f32) {
    let mut rng = Rng::new(seed ^ (u64::from(texel) + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    (rng.next_f32(), rng.next_f32())
}

/// Ray `k` of `n` of a texel's pattern, rotated by its offsets: a Hammersley point.
fn pattern(k: u32, n: u32, offsets: (f32, f32)) -> (f32, f32) {
    let fract = |x: f32| x - x.floor();
    (
        fract((k as f32 + 0.5) / n as f32 + offsets.0),
        fract(k.reverse_bits() as f32 * 2.328_306_4e-10 + offsets.1),
    )
}

/// Barycentrics `(u, v)` of where a ray meets a triangle, as `Triangle::intersect` finds them.
fn barycentrics(t: &Triangle, origin: Vec3, direction: Vec3) -> (f32, f32) {
    let e1 = t.b - t.a;
    let e2 = t.c - t.a;
    let p = direction.cross(e2);
    let inverse = 1.0 / e1.dot(p);
    let s = origin - t.a;
    let q = s.cross(e1);
    (s.dot(p) * inverse, direction.dot(q) * inverse)
}

/// How far from the surface a secondary ray starts, against meeting it again at once.
const BIAS: f32 = 1e-4;

/// Bakes the maps on the CPU, the texels on the worker pool: the reference.
pub fn bake_maps(low: &BakeMesh, high: &BakeMesh, settings: &MeshMapSettings) -> MeshMaps {
    let samples = texel_samples(low, settings.width, settings.height);
    let high = HighPoly::new(high);
    bake_samples(&samples, &high, settings)
}

/// [`bake_maps`] with each texel's ray from a cage mesh rather than `ray_distance` out along
/// the normal: an error where the cage is not the low-poly mesh's shape.
pub fn bake_maps_with_cage(
    low: &BakeMesh,
    cage: &BakeMesh,
    high: &BakeMesh,
    settings: &MeshMapSettings,
) -> Result<MeshMaps, String> {
    let samples = texel_samples_with_cage(low, cage, settings.width, settings.height)?;
    let high = HighPoly::new(high);
    Ok(bake_samples(&samples, &high, settings))
}

/// The CPU bake of texels already found.
pub fn bake_samples(
    samples: &[TexelSample],
    high: &HighPoly,
    settings: &MeshMapSettings,
) -> MeshMaps {
    let baked = ackee_core::tasks::par_map(samples.to_vec(), |sample| {
        (sample.texel, bake_texel(&sample, high, settings))
    });
    let mut maps = MeshMaps::empty(settings.width, settings.height);
    for (texel, result) in baked {
        if let Some(texel_maps) = result {
            maps.write(texel, texel_maps);
        }
    }
    maps
}

/// One texel's values: normal, position, ambient occlusion, thickness and curvature.
#[derive(Debug, Clone, Copy)]
struct TexelMaps {
    normal: [f32; 3],
    position: [f32; 3],
    ao: f32,
    thickness: f32,
    curvature: f32,
}

impl MeshMaps {
    fn write(&mut self, texel: u32, values: TexelMaps) {
        let i = texel as usize;
        self.coverage[i] = true;
        self.normal[i] = values.normal;
        self.position[i] = values.position;
        self.ao[i] = values.ao;
        self.thickness[i] = values.thickness;
        self.curvature[i] = values.curvature;
    }
}

fn bake_texel(
    sample: &TexelSample,
    high: &HighPoly,
    settings: &MeshMapSettings,
) -> Option<TexelMaps> {
    let (origin, direction, reach) = sample.ray(settings.ray_distance);
    let hit = high.bvh.intersect(origin, direction, reach)?;
    let triangle = &high.bvh.triangles()[hit.triangle];
    let (u, v) = barycentrics(triangle, origin, direction);
    let (normal, curvature) = high.shade(triangle.material as usize, u, v);
    let point = origin + direction * hit.distance;
    let offsets = texel_offsets(settings.seed, sample.texel);
    let ao_rays = settings.ao_rays.max(1);
    let mut open = 0u32;
    for k in 0..ao_rays {
        let (a, b) = pattern(k, ao_rays, offsets);
        let ray = cosine_about(normal, a, b);
        if !high
            .bvh
            .occluded(point + normal * BIAS, ray, settings.ao_distance)
        {
            open += 1;
        }
    }
    let thickness_rays = settings.thickness_rays.max(1);
    let mut travelled = 0.0f32;
    for k in 0..thickness_rays {
        let (a, b) = pattern(k, thickness_rays, offsets);
        let ray = cosine_about(-normal, a, b);
        let distance = high
            .bvh
            .intersect(point - normal * BIAS, ray, settings.thickness_distance)
            .map_or(settings.thickness_distance, |h| h.distance);
        travelled += distance;
    }
    let tangent_space = [
        normal.dot(sample.tangent),
        normal.dot(sample.bitangent),
        normal.dot(sample.normal),
    ];
    Some(TexelMaps {
        normal: Vec3::from(tangent_space).normalize_or(Vec3::Z).to_array(),
        position: point.to_array(),
        ao: open as f32 / ao_rays as f32,
        thickness: travelled / thickness_rays as f32 / settings.thickness_distance,
        curvature,
    })
}

// ---- The GPU ----------------------------------------------------------------------------------

const MAPS_WGSL: &str = r#"
struct Params {
    ray_distance: f32, ao_distance: f32, thickness_distance: f32, bias: f32,
    ao_rays: u32, thickness_rays: u32, nodes: u32, p0: u32,
}
@group(0) @binding(1) var<uniform> params: Params;
// Per texel: its ray's start and reach, the ray's direction, the surface's normal, tangent
// and bitangent, and the pattern's offsets.
@group(0) @binding(2) var<storage, read> samples: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> nodes: array<vec4<u32>>;
// Per triangle (in the BVH's order): its corners, then its index in the mesh.
@group(0) @binding(4) var<storage, read> triangles: array<vec4<f32>>;
// Per triangle of the mesh: its corners' normals and curvatures.
@group(0) @binding(5) var<storage, read> shading: array<vec4<f32>>;
// Per texel: covered, normal (3), position (3), ao, thickness, curvature, two spare.
@group(0) @binding(6) var<storage, read_write> out: array<f32>;

const TAU: f32 = 6.28318530717958647692;

fn corner(t: u32, k: u32) -> vec3<f32> { return triangles[4u * t + k].xyz; }

fn normalize_or(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length_squared = dot(v, v);
    if (length_squared > 0.0) { return v * (1.0 / sqrt(length_squared)); }
    return fallback;
}

// `Triangle::intersect`: the distance, or -1.
fn intersect(t: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> f32 {
    let a = corner(t, 0u);
    let e1 = corner(t, 1u) - a;
    let e2 = corner(t, 2u) - a;
    let p = cross(direction, e2);
    let det = dot(e1, p);
    if (abs(det) < 1e-12) { return -1.0; }
    let inverse = 1.0 / det;
    let s = origin - a;
    let u = dot(s, p) * inverse;
    if (u < 0.0 || u > 1.0) { return -1.0; }
    let q = cross(s, e1);
    let v = dot(direction, q) * inverse;
    if (v < 0.0 || u + v > 1.0) { return -1.0; }
    let distance = dot(e2, q) * inverse;
    if (distance > 1e-4 && distance < limit) { return distance; }
    return -1.0;
}

fn entry(index: u32, origin: vec3<f32>, inverse: vec3<f32>, limit: f32) -> f32 {
    let low = bitcast<vec3<f32>>(nodes[2u * index].xyz);
    let high = bitcast<vec3<f32>>(nodes[2u * index + 1u].xyz);
    let t1 = (low - origin) * inverse;
    let t2 = (high - origin) * inverse;
    let near = max(max(max(min(t1.x, t2.x), min(t1.y, t2.y)), min(t1.z, t2.z)), 0.0);
    let far = min(min(min(max(t1.x, t2.x), max(t1.y, t2.y)), max(t1.z, t2.z)), limit);
    if (near <= far) { return near; }
    return -1.0;
}

// The nearest hit within `limit`: (distance, the BVH's triangle), or a distance of -1.
fn closest(origin: vec3<f32>, direction: vec3<f32>, max_distance: f32, any: bool) -> vec2<f32> {
    if (params.nodes == 0u) { return vec2<f32>(-1.0, 0.0); }
    var inverse: vec3<f32>;
    for (var c = 0u; c < 3u; c++) {
        var d = direction[c];
        if (abs(d) < 1e-20) { d = select(1e-20, -1e-20, d < 0.0); }
        inverse[c] = 1.0 / d;
    }
    var limit = max_distance;
    var best = vec2<f32>(-1.0, 0.0);
    var stack: array<u32, 64>;
    stack[0] = 0u;
    var top = 1u;
    while (top > 0u) {
        top = top - 1u;
        let index = stack[top];
        if (entry(index, origin, inverse, limit) < 0.0) { continue; }
        let low = nodes[2u * index];
        let high = nodes[2u * index + 1u];
        if (high.w > 0u) {
            for (var t = low.w; t < low.w + high.w; t++) {
                let distance = intersect(t, origin, direction, limit);
                if (distance >= 0.0) {
                    limit = distance;
                    best = vec2<f32>(distance, f32(t));
                    if (any) { return best; }
                }
            }
            continue;
        }
        if (top + 2u > 64u) { return best; }
        let first = index + 1u;
        let second = low.w;
        let near_first = entry(first, origin, inverse, limit);
        let near_second = entry(second, origin, inverse, limit);
        if (near_first >= 0.0 && near_second >= 0.0 && near_second < near_first) {
            stack[top] = first;
            stack[top + 1u] = second;
        } else {
            stack[top] = second;
            stack[top + 1u] = first;
        }
        top = top + 2u;
    }
    return best;
}

fn cosine_about(normal: vec3<f32>, u: f32, v: f32) -> vec3<f32> {
    let s = select(-1.0, 1.0, normal.z >= 0.0);
    let a = -1.0 / (s + normal.z);
    let b = normal.x * normal.y * a;
    let tangent = vec3<f32>(1.0 + s * normal.x * normal.x * a, s * b, -s * normal.x);
    let bitangent = vec3<f32>(b, s + normal.y * normal.y * a, -normal.y);
    let r = sqrt(u);
    let phi = TAU * v;
    return normalize_or(tangent * (r * cos(phi)) + bitangent * (r * sin(phi))
        + normal * sqrt(max(1.0 - u, 0.0)), normal);
}

fn pattern(k: u32, n: u32, offsets: vec2<f32>) -> vec2<f32> {
    let a = (f32(k) + 0.5) / f32(n) + offsets.x;
    let b = f32(reverseBits(k)) * 2.3283064e-10 + offsets.y;
    return vec2<f32>(a - floor(a), b - floor(b));
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = slice.offset + id.x;
    if (i >= slice.count) { return; }
    let origin = samples[6u * i].xyz;
    let reach = samples[6u * i].w;
    let direction = samples[6u * i + 1u].xyz;
    let surface = samples[6u * i + 2u].xyz;
    let tangent = samples[6u * i + 3u].xyz;
    let bitangent = samples[6u * i + 4u].xyz;
    let offsets = samples[6u * i + 5u].xy;
    let o = 12u * i;
    let hit = closest(origin, direction, reach, false);
    if (hit.x < 0.0) { out[o] = 0.0; return; }
    let t = u32(hit.y);
    // Barycentrics as `barycentrics` finds them, then the mesh's triangle's shading.
    let a = corner(t, 0u);
    let e1 = corner(t, 1u) - a;
    let e2 = corner(t, 2u) - a;
    let p = cross(direction, e2);
    let inverse = 1.0 / dot(e1, p);
    let s = origin - a;
    let u = dot(s, p) * inverse;
    let v = dot(direction, cross(s, e1)) * inverse;
    let w = 1.0 - u - v;
    let mesh_triangle = u32(triangles[4u * t + 3u].x);
    let n0 = shading[3u * mesh_triangle];
    let n1 = shading[3u * mesh_triangle + 1u];
    let n2 = shading[3u * mesh_triangle + 2u];
    let normal = normalize_or(n0.xyz * w + n1.xyz * u + n2.xyz * v, vec3<f32>(0.0, 1.0, 0.0));
    let curvature = n0.w * w + n1.w * u + n2.w * v;
    let point = origin + direction * hit.x;
    var open = 0u;
    for (var k = 0u; k < params.ao_rays; k++) {
        let ab = pattern(k, params.ao_rays, offsets);
        let ray = cosine_about(normal, ab.x, ab.y);
        if (closest(point + normal * params.bias, ray, params.ao_distance, true).x < 0.0) {
            open = open + 1u;
        }
    }
    var travelled = 0.0;
    for (var k = 0u; k < params.thickness_rays; k++) {
        let ab = pattern(k, params.thickness_rays, offsets);
        let ray = cosine_about(-normal, ab.x, ab.y);
        let h = closest(point - normal * params.bias, ray, params.thickness_distance, false);
        travelled += select(params.thickness_distance, h.x, h.x >= 0.0);
    }
    let tangent_space = normalize_or(vec3<f32>(dot(normal, tangent), dot(normal, bitangent),
                                               dot(normal, surface)), vec3<f32>(0.0, 0.0, 1.0));
    out[o] = 1.0;
    out[o + 1u] = tangent_space.x;
    out[o + 2u] = tangent_space.y;
    out[o + 3u] = tangent_space.z;
    out[o + 4u] = point.x;
    out[o + 5u] = point.y;
    out[o + 6u] = point.z;
    out[o + 7u] = f32(open) / f32(params.ao_rays);
    out[o + 8u] = travelled / f32(params.thickness_rays) / params.thickness_distance;
    out[o + 9u] = curvature;
}
"#;

/// [`bake_maps`] on a GPU the caller holds: the texels found on the CPU, every ray traced on
/// the GPU in its own floats. Held to the CPU's within [`MapTolerance`].
pub fn bake_maps_gpu(
    jobs: &mut GpuJobs,
    low: &BakeMesh,
    high: &BakeMesh,
    settings: &MeshMapSettings,
) -> Result<MeshMaps, String> {
    bake_maps_gpu_with(jobs, low, None, high, settings)
}

/// [`bake_maps_gpu`] with a cage mesh, as [`bake_maps_with_cage`].
pub fn bake_maps_gpu_with(
    jobs: &mut GpuJobs,
    low: &BakeMesh,
    cage: Option<&BakeMesh>,
    high: &BakeMesh,
    settings: &MeshMapSettings,
) -> Result<MeshMaps, String> {
    jobs.begin()?;
    // FXC rejects the kernel's walk of the hierarchy (a stack in an array it indexes).
    jobs.require_dxc("the mesh-map bake")?;
    let samples = match cage {
        Some(cage) => texel_samples_with_cage(low, cage, settings.width, settings.height)?,
        None => texel_samples(low, settings.width, settings.height),
    };
    let high = HighPoly::new(high);
    let mut packed: Vec<[f32; 4]> = Vec::with_capacity(samples.len() * 6);
    for sample in &samples {
        let (a, b) = texel_offsets(settings.seed, sample.texel);
        let (origin, direction, reach) = sample.ray(settings.ray_distance);
        packed.push(origin.extend(reach).to_array());
        packed.push(direction.extend(0.0).to_array());
        packed.push(sample.normal.extend(0.0).to_array());
        packed.push(sample.tangent.extend(0.0).to_array());
        packed.push(sample.bitangent.extend(0.0).to_array());
        packed.push([a, b, 0.0, 0.0]);
    }
    let mut nodes = high.bvh.gpu_nodes();
    let node_count = (nodes.len() / 8) as u32;
    nodes.resize(nodes.len().max(8), 0);
    let mut triangles: Vec<[f32; 4]> = high
        .bvh
        .triangles()
        .iter()
        .flat_map(|t| {
            [
                t.a.extend(0.0).to_array(),
                t.b.extend(0.0).to_array(),
                t.c.extend(0.0).to_array(),
                [t.material as f32, 0.0, 0.0, 0.0],
            ]
        })
        .collect();
    triangles.resize(triangles.len().max(4), [0.0; 4]);
    if high.indices.len() / 3 >= 1 << 24 {
        return Err("a high-poly mesh of over 16 million triangles".to_owned());
    }
    let mut shading: Vec<[f32; 4]> = high
        .indices
        .iter()
        .map(|&i| {
            let n = high.normals[i as usize];
            [n.x, n.y, n.z, high.curvature[i as usize]]
        })
        .collect();
    shading.resize(shading.len().max(3), [0.0; 4]);
    let params: [u32; 8] = [
        settings.ray_distance.to_bits(),
        settings.ao_distance.to_bits(),
        settings.thickness_distance.to_bits(),
        BIAS.to_bits(),
        settings.ao_rays.max(1),
        settings.thickness_rays.max(1),
        node_count,
        0,
    ];
    let count = samples.len() as u32;
    let mut maps = MeshMaps::empty(settings.width, settings.height);
    if count == 0 {
        return Ok(maps);
    }
    let out = jobs.run_kernel(
        "mesh maps",
        &format!("{KERNEL_PRELUDE}{MAPS_WGSL}"),
        count,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&packed)),
            Binding::Read(bytemuck::cast_slice(&nodes)),
            Binding::Read(bytemuck::cast_slice(&triangles)),
            Binding::Read(bytemuck::cast_slice(&shading)),
            Binding::Output(u64::from(count) * 12 * 4),
        ],
    )?;
    let values: &[f32] = bytemuck::cast_slice(&out[0]);
    for (k, sample) in samples.iter().enumerate() {
        let v = &values[12 * k..12 * k + 12];
        if v[0] != 1.0 {
            continue;
        }
        maps.write(
            sample.texel,
            TexelMaps {
                normal: [v[1], v[2], v[3]],
                position: [v[4], v[5], v[6]],
                ao: v[7],
                thickness: v[8],
                curvature: v[9],
            },
        );
    }
    Ok(maps)
}

/// How far a GPU bake may be from the CPU's. A ray that grazes an edge can meet a different
/// triangle on each, so a few texels may differ by more; the rest must be close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapTolerance {
    /// The share of covered texels allowed past the limits below (they still count in the
    /// means).
    pub outliers: f64,
    /// Degrees between the two normals.
    pub normal_degrees: f64,
    /// Of the bake's extent, between the two positions.
    pub position: f64,
    /// Ambient occlusion and thickness: two of their rays' worth.
    pub ray_shares: f64,
    pub curvature: f64,
    /// The largest mean normal difference, in degrees.
    pub mean_normal_degrees: f64,
}

impl Default for MapTolerance {
    fn default() -> Self {
        Self {
            outliers: 0.005,
            normal_degrees: 0.5,
            position: 1e-4,
            ray_shares: 2.0,
            curvature: 1e-3,
            mean_normal_degrees: 0.05,
        }
    }
}

/// How far apart two bakes of the same maps are.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MapDifference {
    pub covered: usize,
    /// Texels covered in one and not the other.
    pub coverage_differs: usize,
    pub outliers: usize,
    pub mean_normal_degrees: f64,
    pub worst_normal_degrees: f64,
    pub mean_ao: f64,
    pub mean_thickness: f64,
}

impl MeshMaps {
    /// How far these maps (a GPU bake) are from `reference` (the CPU's), and whether that is
    /// within `tolerance` for a bake with `settings`.
    pub fn held_to(
        &self,
        reference: &MeshMaps,
        settings: &MeshMapSettings,
        tolerance: &MapTolerance,
    ) -> Result<MapDifference, String> {
        if (self.width, self.height) != (reference.width, reference.height) {
            return Err("maps of different sizes".to_owned());
        }
        let extent = reference
            .position
            .iter()
            .zip(&reference.coverage)
            .filter(|(_, c)| **c)
            .fold(0.0f32, |m, (p, _)| {
                m.max(Vec3::from(*p).abs().max_element())
            })
            .max(1e-6);
        let ao_step = tolerance.ray_shares / f64::from(settings.ao_rays.max(1));
        let thickness_step = tolerance.ray_shares / f64::from(settings.thickness_rays.max(1));
        let mut difference = MapDifference::default();
        let (mut normal_sum, mut ao_sum, mut thickness_sum) = (0.0f64, 0.0f64, 0.0f64);
        for i in 0..self.coverage.len() {
            match (self.coverage[i], reference.coverage[i]) {
                (true, true) => {}
                (false, false) => continue,
                _ => {
                    difference.coverage_differs += 1;
                    difference.outliers += 1;
                    continue;
                }
            }
            difference.covered += 1;
            let angle = f64::from(
                Vec3::from(self.normal[i])
                    .angle_between(Vec3::from(reference.normal[i]))
                    .to_degrees(),
            );
            let angle = if angle.is_nan() { 0.0 } else { angle };
            let position = f64::from(
                (Vec3::from(self.position[i]) - Vec3::from(reference.position[i])).length()
                    / extent,
            );
            let ao = f64::from((self.ao[i] - reference.ao[i]).abs());
            let thickness = f64::from((self.thickness[i] - reference.thickness[i]).abs());
            let curvature = f64::from((self.curvature[i] - reference.curvature[i]).abs());
            normal_sum += angle;
            ao_sum += ao;
            thickness_sum += thickness;
            difference.worst_normal_degrees = difference.worst_normal_degrees.max(angle);
            if angle > tolerance.normal_degrees
                || position > tolerance.position
                || ao > ao_step + 1e-6
                || thickness > thickness_step + 1e-6
                || curvature > tolerance.curvature
            {
                difference.outliers += 1;
            }
        }
        let covered = difference.covered.max(1) as f64;
        difference.mean_normal_degrees = normal_sum / covered;
        difference.mean_ao = ao_sum / covered;
        difference.mean_thickness = thickness_sum / covered;
        let allowed = (tolerance.outliers * covered).ceil() as usize;
        if difference.outliers > allowed {
            return Err(format!(
                "{} of {} texels differ past the tolerance (at most {allowed})",
                difference.outliers, difference.covered
            ));
        }
        if difference.mean_normal_degrees > tolerance.mean_normal_degrees {
            return Err(format!(
                "the normals differ by {:.4} degrees on average",
                difference.mean_normal_degrees
            ));
        }
        Ok(difference)
    }
}

/// [`bake_maps`] on the device asked for (Phase 57h): the GPU's maps are held to the CPU's
/// within [`MapTolerance`], so `auto` keeps the CPU (the maps go into a cook's textures).
pub fn bake_maps_on(
    low: &BakeMesh,
    high: &BakeMesh,
    settings: &MeshMapSettings,
    device: ToolDevice,
    verify: bool,
) -> Result<(MeshMaps, Ran), String> {
    bake_maps_with_cage_on(low, None, high, settings, device, verify)
}

/// [`bake_maps_on`] with a cage mesh where one is given ([`bake_maps_with_cage`]): an error
/// where the cage is not the low-poly mesh's shape.
pub fn bake_maps_with_cage_on(
    low: &BakeMesh,
    cage: Option<&BakeMesh>,
    high: &BakeMesh,
    settings: &MeshMapSettings,
    device: ToolDevice,
    verify: bool,
) -> Result<(MeshMaps, Ran), String> {
    if let Some(cage) = cage {
        // Refused before either device starts.
        texel_samples_with_cage(low, cage, 1, 1)?;
    }
    let tolerance = MapTolerance::default();
    let compare =
        |gpu: &MeshMaps, cpu: &MeshMaps| gpu.held_to(cpu, settings, &tolerance).map(|_| ());
    let task = Task {
        name: "mesh maps",
        equivalence: Equivalence::Within(tolerance.normal_degrees),
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| bake_maps_gpu_with(jobs, low, cage, high, settings),
        || match cage {
            Some(cage) => {
                bake_maps_with_cage(low, cage, high, settings).expect("the cage was checked above")
            }
            None => bake_maps(low, high, settings),
        },
    )
}
