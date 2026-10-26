//! Octahedral impostors baked as a tool job (Phase 57f): Phase 51g's atlas -- `frames ×
//! frames` views of a model, each orthographic over the sphere round it from a direction on
//! the octahedron (or its upper half) -- traced by rays rather than drawn, on the CPU (the
//! reference) or on the GPU through `ackee_gpu_jobs`, held to it within [`AtlasTolerance`].
//!
//! Each texel of a view sends one ray from the sphere's front along the view, as the
//! renderer's bake rasterizes one sample at the texel's centre, and keeps the first surface it
//! meets that is not cut out (a masked material's texel below its cutoff is passed over):
//!
//! - **colour and coverage**: the material's base colour times its texture there, sampled
//!   trilinearly from the texture's box-filtered mips at the level the texel's footprint on
//!   the surface asks for, stored as sRGB with full coverage (premultiplied: the background is
//!   all zeros), as the renderer's `ALBEDO_FORMAT` holds it;
//! - **normal and depth**: the surface's interpolated normal in the model's space, turned to
//!   face the viewer where the ray met a back face, as `0.5 + 0.5·n`, and how far towards the
//!   viewer the surface is (0 at the sphere's back, 1 at its front), as the renderer's
//!   `NORMAL_DEPTH_FORMAT` holds it.
//!
//! The atlas is laid out as the renderer's (`ackee_render::impostor`): frame `(i, j)` at
//! column `i` and row `j`, row 0 of a frame at its top (the view's up), and
//! [`ImpostorLayout::frame_direction`] and [`view_axes`] are the renderer's own (the engine's
//! tests hold them to it). `ackee_render`'s `Renderer::impostor_from_atlas` draws an atlas
//! baked here, its mips made as its own bake makes them.

use ackee_asset::{AlphaMode, ImageData, ModelData, TextureData};
use ackee_gpu_jobs::{Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, Task, ToolDevice};
use glam::{Mat4, Vec2, Vec3};

use crate::bvh::{Bvh, Triangle};

/// How an impostor's atlas is laid out: the renderer's `ImpostorSettings` without the
/// roughness it is lit with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImpostorLayout {
    /// Views along each side of the atlas: `frames²` in all, at least two.
    pub frames: u32,
    /// Texels along each side of one view, at least eight.
    pub resolution: u32,
    /// Views from above only, or from every side.
    pub hemisphere: bool,
}

impl Default for ImpostorLayout {
    fn default() -> Self {
        Self {
            frames: 8,
            resolution: 128,
            hemisphere: true,
        }
    }
}

impl ImpostorLayout {
    fn clamped(self) -> Self {
        Self {
            frames: self.frames.max(2),
            resolution: self.resolution.max(8),
            ..self
        }
    }

    /// Texels along each side of the atlas.
    pub fn atlas_size(&self) -> u32 {
        self.frames.max(2) * self.resolution.max(8)
    }

    /// The direction frame `(i, j)` was baked from, from the model towards the viewer:
    /// `ImpostorSettings::frame_direction`.
    pub fn frame_direction(&self, i: u32, j: u32) -> Vec3 {
        let last = (self.frames.max(2) - 1) as f32;
        let (u, v) = (i as f32 / last, j as f32 / last);
        let (fx, fy) = (u * 2.0 - 1.0, v * 2.0 - 1.0);
        if self.hemisphere {
            let x = (fx - fy) * 0.5;
            let z = (fx + fy) * 0.5;
            return Vec3::new(x, (1.0 - x.abs() - z.abs()).max(0.0), z).normalize_or(Vec3::Y);
        }
        let mut n = Vec3::new(fx, 1.0 - fx.abs() - fy.abs(), fy);
        if n.y < 0.0 {
            let (x, z) = (n.x, n.z);
            n.x = (1.0 - z.abs()) * if x >= 0.0 { 1.0 } else { -1.0 };
            n.z = (1.0 - x.abs()) * if z >= 0.0 { 1.0 } else { -1.0 };
        }
        n.normalize_or(Vec3::Y)
    }
}

/// A view's level right and its up, for a view from `toward`: `ackee_render::view_axes`.
pub fn view_axes(toward: Vec3) -> (Vec3, Vec3) {
    let right = Vec3::Y.cross(toward);
    let right = if right.length_squared() < 1e-8 {
        Vec3::X
    } else {
        right.normalize()
    };
    (right, toward.cross(right))
}

/// A material as the bake sees it: its base colour (linear), its base colour texture's mips
/// (sRGB, box-filtered; empty for none) and, for a masked material, its cutoff.
#[derive(Debug, Clone, PartialEq)]
pub struct ImpostorMaterial {
    pub base_color: [f32; 4],
    pub texture: Vec<ImageData>,
    pub cutoff: Option<f32>,
}

impl Default for ImpostorMaterial {
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            texture: Vec::new(),
            cutoff: None,
        }
    }
}

/// One mesh of what is baked, in the model's space: positions, normals, UVs (the first set)
/// and three indices a triangle, with its material.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImpostorMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    pub material: usize,
}

/// What an impostor is baked from: meshes and the materials they wear.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImpostorSource {
    pub meshes: Vec<ImpostorMesh>,
    pub materials: Vec<ImpostorMaterial>,
}

impl ImpostorSource {
    /// A model's primitives placed by their node transforms, with their materials: the base
    /// colour factor, the base colour texture (a cooked one decoded from its top level; a
    /// streamed one, whose top levels are not in the model, is left out) and a masked
    /// material's cutoff. A primitive with no material wears the default (white).
    pub fn from_model(model: &ModelData) -> Self {
        let mut materials: Vec<ImpostorMaterial> = model
            .materials
            .iter()
            .map(|material| ImpostorMaterial {
                base_color: material.base_color_factor,
                texture: material
                    .base_color_texture
                    .as_ref()
                    .and_then(|texture| model.images.get(texture.image))
                    .and_then(|image| match image {
                        TextureData::Image(image) => Some(image.clone()),
                        TextureData::Cooked(cooked) => Some(cooked.decode_level(0)),
                        // A streamed texture's top levels are not in the model.
                        TextureData::Streamed(_) => None,
                    })
                    .map(|top| {
                        top.mip_chain_with(
                            ackee_asset::ColorSpace::Srgb,
                            ackee_asset::MipFilter::Box,
                        )
                    })
                    .unwrap_or_default(),
                cutoff: (material.alpha_mode == AlphaMode::Mask).then_some(material.alpha_cutoff),
            })
            .collect();
        let default_material = materials.len();
        materials.push(ImpostorMaterial::default());
        let meshes = model
            .primitives
            .iter()
            .map(|primitive| {
                let transform = Mat4::from_cols_array_2d(&primitive.transform);
                let normal_matrix = glam::Mat3::from_mat4(transform).inverse().transpose();
                let mesh = &primitive.mesh;
                let count = mesh.positions.len();
                ImpostorMesh {
                    positions: mesh
                        .positions
                        .iter()
                        .map(|&p| transform.transform_point3(Vec3::from(p)))
                        .collect(),
                    normals: (0..count)
                        .map(|v| {
                            let n = mesh.normals.get(v).copied().unwrap_or([0.0, 1.0, 0.0]);
                            (normal_matrix * Vec3::from(n)).normalize_or(Vec3::Y)
                        })
                        .collect(),
                    uvs: (0..count)
                        .map(|v| Vec2::from(mesh.uvs.get(v).copied().unwrap_or([0.0, 0.0])))
                        .collect(),
                    indices: match mesh.indices.is_empty() {
                        true => (0..count as u32).collect(),
                        false => mesh.indices.clone(),
                    },
                    material: primitive.material.unwrap_or(default_material),
                }
            })
            .collect();
        Self { meshes, materials }
    }

    /// The sphere round the meshes' bounds, as the renderer's bake takes it: the centre of the
    /// box round every position, and half its diagonal.
    pub fn bounding_sphere(&self) -> (Vec3, f32) {
        let (mut low, mut high) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for mesh in &self.meshes {
            for &p in &mesh.positions {
                low = low.min(p);
                high = high.max(p);
            }
        }
        if low.x > high.x {
            return (Vec3::ZERO, 1.0);
        }
        let center = (low + high) * 0.5;
        (center, ((high - low) * 0.5).length().max(1e-3))
    }
}

/// A baked atlas: `atlas_size²` texels row by row, each four bytes, as the renderer's two
/// textures hold them, and the sphere it was baked in.
#[derive(Debug, Clone, PartialEq)]
pub struct ImpostorAtlas {
    pub layout: ImpostorLayout,
    pub center: Vec3,
    pub radius: f32,
    /// Colour (sRGB) and coverage, premultiplied.
    pub albedo: Vec<u8>,
    /// The model-space normal (`0.5 + 0.5·n`) and how far towards the viewer the surface is.
    pub normal_depth: Vec<u8>,
}

impl ImpostorAtlas {
    pub fn size(&self) -> u32 {
        self.layout.atlas_size()
    }

    /// The colour atlas as an image.
    pub fn albedo_image(&self) -> ImageData {
        ImageData {
            width: self.size(),
            height: self.size(),
            rgba8: self.albedo.clone(),
        }
    }

    /// The normal and depth atlas as an image.
    pub fn normal_depth_image(&self) -> ImageData {
        ImageData {
            width: self.size(),
            height: self.size(),
            rgba8: self.normal_depth.clone(),
        }
    }

    /// Texels the model covers.
    pub fn covered(&self) -> usize {
        self.albedo
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|t| t[3] != 0)
            .count()
    }
}

/// The scene a bake traces: every triangle of every mesh in one hierarchy (each triangle's
/// `material` its index in mesh order), and each triangle's corners' normals and UVs, its
/// material and its texel density.
struct Prepared {
    bvh: Bvh,
    /// Per triangle in mesh order: the corners' normals and UVs.
    corners: Vec<[(Vec3, Vec2); 3]>,
    /// Per triangle in mesh order: its material.
    material: Vec<u32>,
    /// Per triangle in mesh order: `sqrt(uv area / world area)`, the UV units a world unit
    /// spans on it (0 where either is degenerate).
    density: Vec<f32>,
}

fn prepare(source: &ImpostorSource) -> Prepared {
    let mut triangles = Vec::new();
    let mut corners = Vec::new();
    let mut material = Vec::new();
    let mut density = Vec::new();
    for mesh in &source.meshes {
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|k| t[k] as usize);
            if a.max(b).max(c) >= mesh.positions.len() {
                continue;
            }
            let p = [mesh.positions[a], mesh.positions[b], mesh.positions[c]];
            let uv = [mesh.uvs[a], mesh.uvs[b], mesh.uvs[c]];
            triangles.push(Triangle {
                a: p[0],
                b: p[1],
                c: p[2],
                material: corners.len() as u32,
            });
            corners.push([
                (mesh.normals[a], uv[0]),
                (mesh.normals[b], uv[1]),
                (mesh.normals[c], uv[2]),
            ]);
            material.push(mesh.material.min(source.materials.len().saturating_sub(1)) as u32);
            let world = (p[1] - p[0]).cross(p[2] - p[0]).length();
            let texture = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs();
            density.push(match world > 0.0 && texture > 0.0 {
                true => (texture / world).sqrt(),
                false => 0.0,
            });
        }
    }
    Prepared {
        bvh: Bvh::new(triangles),
        corners,
        material,
        density,
    }
}

/// sRGB bytes to linear light, the table both devices sample through.
fn decode_table() -> [f32; 256] {
    std::array::from_fn(|byte| {
        let c = byte as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// Linear light to an sRGB byte.
fn encode_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).round() as u8
}

fn unorm8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A level's texel at `uv`, bilinear and repeating, in linear light (alpha as stored).
fn bilinear(level: &ImageData, uv: Vec2, table: &[f32; 256]) -> [f32; 4] {
    let (w, h) = (level.width as i64, level.height as i64);
    let x = uv.x * level.width as f32 - 0.5;
    let y = uv.y * level.height as f32 - 0.5;
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let x0 = (x.floor() as i64).rem_euclid(w);
    let y0 = (y.floor() as i64).rem_euclid(h);
    let (x1, y1) = ((x0 + 1) % w, (y0 + 1) % h);
    let texel = |x: i64, y: i64| {
        let at = ((y * w + x) * 4) as usize;
        let t = &level.rgba8[at..at + 4];
        [
            table[t[0] as usize],
            table[t[1] as usize],
            table[t[2] as usize],
            f32::from(t[3]) / 255.0,
        ]
    };
    let (a, b, c, d) = (texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1));
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bottom = c[k] + (d[k] - c[k]) * fx;
        top + (bottom - top) * fy
    })
}

/// A texture's colour at `uv` and mip level `lod`: the two nearest levels, each bilinear,
/// blended.
fn sample(levels: &[ImageData], uv: Vec2, lod: f32, table: &[f32; 256]) -> [f32; 4] {
    let last = (levels.len() - 1) as f32;
    let lod = lod.clamp(0.0, last);
    let base = lod.floor();
    let f = lod - base;
    let first = bilinear(&levels[base as usize], uv, table);
    if f <= 0.0 || base >= last {
        return first;
    }
    let second = bilinear(&levels[base as usize + 1], uv, table);
    std::array::from_fn(|k| first[k] + (second[k] - first[k]) * f)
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

/// The mip level a texel's footprint asks for on a triangle: the footprint (`world` units
/// across) over the triangle's texels a world unit, stretched by how obliquely the view meets
/// it, in texels of the texture's top level.
fn level_of(density: f32, footprint: f32, cosine: f32, levels: &[ImageData]) -> f32 {
    let top = &levels[0];
    let texels = density * footprint * (top.width as f32 * top.height as f32).sqrt()
        / cosine.abs().max(0.05);
    texels.max(1e-6).log2()
}

/// One texel of the atlas on the CPU: its colour and its normal and depth.
fn bake_texel(
    prepared: &Prepared,
    source: &ImpostorSource,
    layout: &ImpostorLayout,
    (center, radius): (Vec3, f32),
    texel: u32,
    table: &[f32; 256],
) -> ([u8; 4], [u8; 4]) {
    let size = layout.atlas_size();
    let res = layout.resolution;
    let (x, y) = (texel % size, texel / size);
    let toward = layout.frame_direction(x / res, y / res);
    let (right, up) = view_axes(toward);
    let r = radius.max(1e-4);
    let nx = ((x % res) as f32 + 0.5) / res as f32 * 2.0 - 1.0;
    let ny = 1.0 - ((y % res) as f32 + 0.5) / res as f32 * 2.0;
    let origin = center + right * (nx * r) + up * (ny * r) + toward * r;
    let direction = -toward;
    let footprint = 2.0 * r / res as f32;
    let triangles = prepared.bvh.triangles();
    let colour_at = |i: usize, t: &Triangle| -> [f32; 4] {
        let m = prepared.material[t.material as usize] as usize;
        let material = &source.materials[m];
        let mut colour = material.base_color;
        if !material.texture.is_empty() {
            let (u, v) = barycentrics(t, origin, direction);
            let w = 1.0 - u - v;
            let c = &prepared.corners[t.material as usize];
            let uv = c[0].1 * w + c[1].1 * u + c[2].1 * v;
            let cosine = triangles[i].normal().dot(toward);
            let lod = level_of(
                prepared.density[t.material as usize],
                footprint,
                cosine,
                &material.texture,
            );
            let texel = sample(&material.texture, uv, lod, table);
            for k in 0..4 {
                colour[k] *= texel[k];
            }
        }
        colour
    };
    let hit = prepared
        .bvh
        .intersect_where(origin, direction, 2.0 * r, |i, _| {
            let t = &triangles[i];
            let m = prepared.material[t.material as usize] as usize;
            match source.materials[m].cutoff {
                Some(cutoff) => colour_at(i, t)[3] >= cutoff,
                None => true,
            }
        });
    let Some(hit) = hit else {
        return ([0; 4], [0; 4]);
    };
    let t = &triangles[hit.triangle];
    let colour = colour_at(hit.triangle, t);
    let (u, v) = barycentrics(t, origin, direction);
    let w = 1.0 - u - v;
    let c = &prepared.corners[t.material as usize];
    let normal = (c[0].0 * w + c[1].0 * u + c[2].0 * v).normalize_or(Vec3::Y);
    let front = (t.b - t.a).cross(t.c - t.a).dot(toward) > 0.0;
    let normal = if front { normal } else { -normal };
    let point = origin + direction * hit.distance;
    let closeness = (point - center).dot(toward) / r * 0.5 + 0.5;
    (
        [
            encode_srgb(colour[0]),
            encode_srgb(colour[1]),
            encode_srgb(colour[2]),
            255,
        ],
        [
            unorm8(normal.x * 0.5 + 0.5),
            unorm8(normal.y * 0.5 + 0.5),
            unorm8(normal.z * 0.5 + 0.5),
            unorm8(closeness),
        ],
    )
}

/// Bakes an impostor's atlas on the CPU, rows of texels on the worker pool: the reference.
pub fn bake_impostor(source: &ImpostorSource, layout: ImpostorLayout) -> ImpostorAtlas {
    let layout = layout.clamped();
    let sphere = source.bounding_sphere();
    let prepared = prepare(source);
    let table = decode_table();
    let size = layout.atlas_size();
    let rows = ackee_core::tasks::par_map((0..size).collect(), |y| {
        let mut albedo = Vec::with_capacity(size as usize * 4);
        let mut normal_depth = Vec::with_capacity(size as usize * 4);
        for x in 0..size {
            let (a, n) = bake_texel(&prepared, source, &layout, sphere, y * size + x, &table);
            albedo.extend_from_slice(&a);
            normal_depth.extend_from_slice(&n);
        }
        (albedo, normal_depth)
    });
    let mut atlas = ImpostorAtlas {
        layout,
        center: sphere.0,
        radius: sphere.1,
        albedo: Vec::with_capacity((size * size * 4) as usize),
        normal_depth: Vec::with_capacity((size * size * 4) as usize),
    };
    for (albedo, normal_depth) in rows {
        atlas.albedo.extend_from_slice(&albedo);
        atlas.normal_depth.extend_from_slice(&normal_depth);
    }
    atlas
}

// ---- The GPU ----------------------------------------------------------------------------------

const IMPOSTOR_WGSL: &str = r#"
struct Params {
    center: vec3<f32>, radius: f32,
    frames: u32, resolution: u32, hemisphere: u32, nodes: u32,
}
@group(0) @binding(1) var<uniform> params: Params;
@group(0) @binding(2) var<storage, read> nodes: array<vec4<u32>>;
// Per triangle in the hierarchy's order: its corners, then (its index in mesh order, -, -, -).
@group(0) @binding(3) var<storage, read> triangles: array<vec4<f32>>;
// Per triangle in mesh order: three corners of (normal, u), then (v0, v1, v2, density), then
// (material, -, -, -).
@group(0) @binding(4) var<storage, read> shading: array<vec4<f32>>;
// Per material: its base colour, then (first level, levels, masked, cutoff bits).
@group(0) @binding(5) var<storage, read> materials: array<vec4<u32>>;
// Per mip level of every texture: (first texel, width, height, -).
@group(0) @binding(6) var<storage, read> levels: array<vec4<u32>>;
// sRGB bytes to linear light as 256 floats' bits, then every level's texels as RGBA8 (eight
// storage buffers is all a device must allow).
@group(0) @binding(7) var<storage, read> texels: array<u32>;
@group(0) @binding(8) var<storage, read_write> albedo_out: array<u32>;
@group(0) @binding(9) var<storage, read_write> normal_out: array<u32>;

fn decode(byte: u32) -> f32 { return bitcast<f32>(texels[byte]); }

fn corner(t: u32, k: u32) -> vec3<f32> { return triangles[4u * t + k].xyz; }
fn mesh_index(t: u32) -> u32 { return bitcast<u32>(triangles[4u * t + 3u].x); }

fn normalize_or(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let length_squared = dot(v, v);
    if (length_squared > 0.0) { return v * (1.0 / sqrt(length_squared)); }
    return fallback;
}

fn frame_direction(i: u32, j: u32) -> vec3<f32> {
    let last = f32(max(params.frames, 2u) - 1u);
    let fx = f32(i) / last * 2.0 - 1.0;
    let fy = f32(j) / last * 2.0 - 1.0;
    if (params.hemisphere == 1u) {
        let x = (fx - fy) * 0.5;
        let z = (fx + fy) * 0.5;
        return normalize_or(vec3<f32>(x, max(1.0 - abs(x) - abs(z), 0.0), z), vec3<f32>(0.0, 1.0, 0.0));
    }
    var n = vec3<f32>(fx, 1.0 - abs(fx) - abs(fy), fy);
    if (n.y < 0.0) {
        let x = n.x;
        let z = n.z;
        n.x = (1.0 - abs(z)) * select(-1.0, 1.0, x >= 0.0);
        n.z = (1.0 - abs(x)) * select(-1.0, 1.0, z >= 0.0);
    }
    return normalize_or(n, vec3<f32>(0.0, 1.0, 0.0));
}

fn texel(level: vec4<u32>, x: i32, y: i32) -> vec4<f32> {
    let t = texels[level.x + u32(y) * level.y + u32(x)];
    return vec4<f32>(decode(t & 255u), decode((t >> 8u) & 255u), decode((t >> 16u) & 255u),
                     f32(t >> 24u) / 255.0);
}

fn bilinear(level: vec4<u32>, uv: vec2<f32>) -> vec4<f32> {
    let w = i32(level.y);
    let h = i32(level.z);
    let x = uv.x * f32(level.y) - 0.5;
    let y = uv.y * f32(level.z) - 0.5;
    let fx = x - floor(x);
    let fy = y - floor(y);
    let x0 = ((i32(floor(x)) % w) + w) % w;
    let y0 = ((i32(floor(y)) % h) + h) % h;
    let x1 = (x0 + 1) % w;
    let y1 = (y0 + 1) % h;
    let top = mix(texel(level, x0, y0), texel(level, x1, y0), fx);
    let bottom = mix(texel(level, x0, y1), texel(level, x1, y1), fx);
    return mix(top, bottom, fy);
}

// A triangle's colour where the ray meets it at barycentrics (u, v).
fn colour_at(t: u32, u: f32, v: f32, toward: vec3<f32>, footprint: f32) -> vec4<f32> {
    let m = mesh_index(t);
    let material = materials[2u * bitcast<u32>(shading[5u * m + 4u].x)];
    let info = materials[2u * bitcast<u32>(shading[5u * m + 4u].x) + 1u];
    var colour = bitcast<vec4<f32>>(material);
    if (info.y > 0u) {
        let w = 1.0 - u - v;
        let vs = shading[5u * m + 3u];
        let uv = vec2<f32>(shading[5u * m].w, vs.x) * w + vec2<f32>(shading[5u * m + 1u].w, vs.y) * u
            + vec2<f32>(shading[5u * m + 2u].w, vs.z) * v;
        let a = corner(t, 0u);
        let geometric = normalize_or(cross(corner(t, 1u) - a, corner(t, 2u) - a), vec3<f32>(0.0));
        let top = levels[info.x];
        let texels_across = vs.w * footprint * sqrt(f32(top.y) * f32(top.z))
            / max(abs(dot(geometric, toward)), 0.05);
        let last = f32(info.y - 1u);
        let lod = clamp(log2(max(texels_across, 1e-6)), 0.0, last);
        let base = floor(lod);
        let f = lod - base;
        var sampled = bilinear(levels[info.x + u32(base)], uv);
        if (f > 0.0 && base < last) {
            sampled = mix(sampled, bilinear(levels[info.x + u32(base) + 1u], uv), f);
        }
        colour = colour * sampled;
    }
    return colour;
}

// `Triangle::intersect`: (distance, u, v), or a distance of -1.
fn intersect(t: u32, origin: vec3<f32>, direction: vec3<f32>, limit: f32) -> vec3<f32> {
    let a = corner(t, 0u);
    let e1 = corner(t, 1u) - a;
    let e2 = corner(t, 2u) - a;
    let p = cross(direction, e2);
    let det = dot(e1, p);
    if (abs(det) < 1e-12) { return vec3<f32>(-1.0, 0.0, 0.0); }
    let inverse = 1.0 / det;
    let s = origin - a;
    let u = dot(s, p) * inverse;
    if (u < 0.0 || u > 1.0) { return vec3<f32>(-1.0, 0.0, 0.0); }
    let q = cross(s, e1);
    let v = dot(direction, q) * inverse;
    if (v < 0.0 || u + v > 1.0) { return vec3<f32>(-1.0, 0.0, 0.0); }
    let distance = dot(e2, q) * inverse;
    if (distance > 1e-4 && distance < limit) { return vec3<f32>(distance, u, v); }
    return vec3<f32>(-1.0, 0.0, 0.0);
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

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = slice.offset + id.x;
    if (i >= slice.count) { return; }
    let res = params.resolution;
    let size = params.frames * res;
    let x = i % size;
    let y = i / size;
    let toward = frame_direction(x / res, y / res);
    var right = cross(vec3<f32>(0.0, 1.0, 0.0), toward);
    if (dot(right, right) < 1e-8) { right = vec3<f32>(1.0, 0.0, 0.0); } else { right = normalize(right); }
    let up = cross(toward, right);
    let r = max(params.radius, 1e-4);
    let nx = (f32(x % res) + 0.5) / f32(res) * 2.0 - 1.0;
    let ny = 1.0 - (f32(y % res) + 0.5) / f32(res) * 2.0;
    let origin = params.center + right * (nx * r) + up * (ny * r) + toward * r;
    let direction = -toward;
    let footprint = 2.0 * r / f32(res);
    albedo_out[i] = 0u;
    normal_out[i] = 0u;
    if (params.nodes == 0u) { return; }
    var inverse: vec3<f32>;
    for (var c = 0u; c < 3u; c++) {
        var d = direction[c];
        if (abs(d) < 1e-20) { d = select(1e-20, -1e-20, d < 0.0); }
        inverse[c] = 1.0 / d;
    }
    var limit = 2.0 * r;
    var best = -1;
    var best_uv = vec2<f32>(0.0);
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
                let hit = intersect(t, origin, direction, limit);
                if (hit.x < 0.0) { continue; }
                let m = bitcast<u32>(shading[5u * mesh_index(t) + 4u].x);
                let info = materials[2u * m + 1u];
                if (info.z == 1u && colour_at(t, hit.y, hit.z, toward, footprint).w < bitcast<f32>(info.w)) {
                    continue;
                }
                limit = hit.x;
                best = i32(t);
                best_uv = hit.yz;
            }
            continue;
        }
        if (top + 2u > 64u) { break; }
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
    if (best < 0) { return; }
    let t = u32(best);
    let colour = colour_at(t, best_uv.x, best_uv.y, toward, footprint);
    let m = mesh_index(t);
    let w = 1.0 - best_uv.x - best_uv.y;
    var normal = normalize_or(shading[5u * m].xyz * w + shading[5u * m + 1u].xyz * best_uv.x
        + shading[5u * m + 2u].xyz * best_uv.y, vec3<f32>(0.0, 1.0, 0.0));
    let a = corner(t, 0u);
    if (dot(cross(corner(t, 1u) - a, corner(t, 2u) - a), toward) <= 0.0) { normal = -normal; }
    let point = origin + direction * limit;
    let closeness = dot(point - params.center, toward) / r * 0.5 + 0.5;
    let srgb = pow(clamp(colour.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.4)) * 1.055
        - vec3<f32>(0.055);
    let linear_part = clamp(colour.rgb, vec3<f32>(0.0), vec3<f32>(1.0)) * 12.92;
    let encoded = select(srgb, linear_part, colour.rgb <= vec3<f32>(0.0031308));
    let bytes = vec3<u32>(round(clamp(encoded, vec3<f32>(0.0), vec3<f32>(1.0)) * 255.0));
    albedo_out[i] = bytes.x | (bytes.y << 8u) | (bytes.z << 16u) | (255u << 24u);
    let nd = vec4<u32>(round(clamp(vec4<f32>(normal * 0.5 + vec3<f32>(0.5), closeness),
                                   vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    normal_out[i] = nd.x | (nd.y << 8u) | (nd.z << 16u) | (nd.w << 24u);
}
"#;

/// [`bake_impostor`] on a GPU the caller holds: one invocation a texel, in the GPU's own
/// floats. Held to the CPU's within [`AtlasTolerance`].
pub fn bake_impostor_gpu(
    jobs: &mut GpuJobs,
    source: &ImpostorSource,
    layout: ImpostorLayout,
) -> Result<ImpostorAtlas, String> {
    jobs.begin()?;
    // FXC rejects the hierarchy walk (a stack in an array it indexes), as the mesh maps'.
    jobs.require_dxc("the impostor bake")?;
    let layout = layout.clamped();
    let (center, radius) = source.bounding_sphere();
    let prepared = prepare(source);
    let mut nodes = prepared.bvh.gpu_nodes();
    let node_count = (nodes.len() / 8) as u32;
    nodes.resize(nodes.len().max(8), 0);
    let mut triangles: Vec<[f32; 4]> = prepared
        .bvh
        .triangles()
        .iter()
        .flat_map(|t| {
            [
                t.a.extend(0.0).to_array(),
                t.b.extend(0.0).to_array(),
                t.c.extend(0.0).to_array(),
                [f32::from_bits(t.material), 0.0, 0.0, 0.0],
            ]
        })
        .collect();
    triangles.resize(triangles.len().max(4), [0.0; 4]);
    let mut shading: Vec<[f32; 4]> = Vec::with_capacity(prepared.corners.len() * 5);
    for (t, corners) in prepared.corners.iter().enumerate() {
        for (normal, uv) in corners {
            shading.push([normal.x, normal.y, normal.z, uv.x]);
        }
        shading.push([
            corners[0].1.y,
            corners[1].1.y,
            corners[2].1.y,
            prepared.density[t],
        ]);
        shading.push([f32::from_bits(prepared.material[t]), 0.0, 0.0, 0.0]);
    }
    shading.resize(shading.len().max(5), [0.0; 4]);
    let mut materials: Vec<[u32; 4]> = Vec::new();
    let mut levels: Vec<[u32; 4]> = Vec::new();
    let mut texels: Vec<u32> = decode_table().iter().map(|v| v.to_bits()).collect();
    for material in &source.materials {
        materials.push(material.base_color.map(f32::to_bits));
        let first = levels.len() as u32;
        for level in &material.texture {
            levels.push([texels.len() as u32, level.width, level.height, 0]);
            texels.extend(
                level
                    .rgba8
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|t| u32::from_le_bytes(*t)),
            );
        }
        materials.push([
            first,
            material.texture.len() as u32,
            u32::from(material.cutoff.is_some()),
            material.cutoff.unwrap_or(0.0).to_bits(),
        ]);
    }
    if texels.len() >= u32::MAX as usize {
        return Err("an impostor's textures past four billion texels".to_owned());
    }
    materials.resize(materials.len().max(2), [0; 4]);
    levels.resize(levels.len().max(1), [0; 4]);
    let params: [u32; 8] = [
        center.x.to_bits(),
        center.y.to_bits(),
        center.z.to_bits(),
        radius.to_bits(),
        layout.frames,
        layout.resolution,
        u32::from(layout.hemisphere),
        node_count,
    ];
    let size = layout.atlas_size();
    let count = size * size;
    let out = jobs.run_kernel(
        "impostor bake",
        &format!("{KERNEL_PRELUDE}{IMPOSTOR_WGSL}"),
        count,
        &[
            Binding::Uniform(bytemuck::cast_slice(&params)),
            Binding::Read(bytemuck::cast_slice(&nodes)),
            Binding::Read(bytemuck::cast_slice(&triangles)),
            Binding::Read(bytemuck::cast_slice(&shading)),
            Binding::Read(bytemuck::cast_slice(&materials)),
            Binding::Read(bytemuck::cast_slice(&levels)),
            Binding::Read(bytemuck::cast_slice(&texels)),
            Binding::Output(u64::from(count) * 4),
            Binding::Output(u64::from(count) * 4),
        ],
    )?;
    let bytes = (count * 4) as usize;
    Ok(ImpostorAtlas {
        layout,
        center,
        radius,
        albedo: out[0][..bytes].to_vec(),
        normal_depth: out[1][..bytes].to_vec(),
    })
}

/// How far a GPU atlas may be from the CPU's. A ray along a silhouette or across an edge
/// between two triangles can meet a different one on each device, so a few texels may differ
/// by anything; the rest must be close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtlasTolerance {
    /// The share of texels covered by either allowed past the limits below.
    pub outliers: f64,
    /// Steps of 255 a colour channel may differ by (sRGB encoding and trilinear filtering in
    /// the GPU's floats).
    pub colour: u8,
    /// Steps a normal's component may differ by.
    pub normal: u8,
    /// Steps the depth may differ by.
    pub depth: u8,
}

impl Default for AtlasTolerance {
    fn default() -> Self {
        Self {
            outliers: 0.005,
            colour: 3,
            normal: 3,
            depth: 1,
        }
    }
}

/// How far apart two atlases are.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AtlasDifference {
    /// Texels covered by either.
    pub covered: usize,
    /// Covered by one and not the other.
    pub coverage_differs: usize,
    pub outliers: usize,
    /// The largest difference of any channel of a texel both cover, in steps of 255.
    pub worst: u8,
    /// The mean colour channel difference over texels both cover.
    pub mean_colour: f64,
}

impl ImpostorAtlas {
    /// How far this atlas (a GPU bake) is from `reference` (the CPU's), and whether that is
    /// within `tolerance`.
    pub fn held_to(
        &self,
        reference: &ImpostorAtlas,
        tolerance: &AtlasTolerance,
    ) -> Result<AtlasDifference, String> {
        if self.layout != reference.layout || self.albedo.len() != reference.albedo.len() {
            return Err("atlases of different layouts".to_owned());
        }
        let mut difference = AtlasDifference::default();
        let mut colour_sum = 0u64;
        let mut both = 0u64;
        for t in 0..self.albedo.len() / 4 {
            let (a, b) = (
                &self.albedo[4 * t..4 * t + 4],
                &reference.albedo[4 * t..4 * t + 4],
            );
            let (n, m) = (
                &self.normal_depth[4 * t..4 * t + 4],
                &reference.normal_depth[4 * t..4 * t + 4],
            );
            match (a[3] != 0, b[3] != 0) {
                (false, false) => continue,
                (true, true) => {}
                _ => {
                    difference.covered += 1;
                    difference.coverage_differs += 1;
                    difference.outliers += 1;
                    continue;
                }
            }
            difference.covered += 1;
            both += 1;
            let step = |x: u8, y: u8| x.abs_diff(y);
            let colour = (0..3).map(|k| step(a[k], b[k])).max().unwrap_or(0);
            let normal = (0..3).map(|k| step(n[k], m[k])).max().unwrap_or(0);
            let depth = step(n[3], m[3]);
            colour_sum += (0..3).map(|k| u64::from(step(a[k], b[k]))).sum::<u64>();
            difference.worst = difference.worst.max(colour).max(normal).max(depth);
            if colour > tolerance.colour || normal > tolerance.normal || depth > tolerance.depth {
                difference.outliers += 1;
            }
        }
        difference.mean_colour = colour_sum as f64 / (3 * both.max(1)) as f64;
        let allowed = (tolerance.outliers * difference.covered.max(1) as f64).ceil() as usize;
        if difference.outliers > allowed {
            return Err(format!(
                "{} of {} covered texels differ past the tolerance (at most {allowed})",
                difference.outliers, difference.covered
            ));
        }
        Ok(difference)
    }
}

/// [`bake_impostor`] on the device asked for (Phase 57f): the GPU's atlas is held to the
/// CPU's within [`AtlasTolerance`], so `auto` keeps the CPU.
pub fn bake_impostor_on(
    source: &ImpostorSource,
    layout: ImpostorLayout,
    device: ToolDevice,
    verify: bool,
) -> Result<(ImpostorAtlas, Ran), String> {
    let tolerance = AtlasTolerance::default();
    let compare =
        |gpu: &ImpostorAtlas, cpu: &ImpostorAtlas| gpu.held_to(cpu, &tolerance).map(|_| ());
    let task = Task {
        name: "impostor bake",
        equivalence: Equivalence::Within(f64::from(tolerance.colour)),
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| bake_impostor_gpu(jobs, source, layout),
        || bake_impostor(source, layout),
    )
}
