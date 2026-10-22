//! Opacity micromaps (Phase 28h, [ADR 0033](../../../docs/adr/0033-ray-scene.md), *Amendment:
//! opacity micromaps*): a masked material's alpha test, baked into four states per
//! micro-triangle so a ray's traversal decides most of a leaf card itself.
//!
//! The ray scene alpha tests a masked material at every candidate hit: the traversal stops,
//! the shader reads the triangle's UVs, samples the base colour's alpha and confirms or refuses
//! the hit. Over foliage that is most of a ray's work. An **opacity micromap** subdivides each
//! triangle `4^level` times along its barycentrics and stores, for each micro-triangle, whether
//! it is **opaque** (a hit commits without a candidate), **transparent** (the ray goes through
//! without one), or **unknown** (a candidate, as today). `VK_EXT_opacity_micromap` and DXR 1.2
//! read the same layout; this module builds it, on the CPU, from the same texels the shader
//! samples.
//!
//! # What is baked, and why it is exact
//!
//! The traced alpha test (`ray_alpha_passes` in `common/ray_scene.wgsl`) samples the base colour
//! at mip [`RAY_ALPHA_MIP`] (clamped to the texture's last level) with bilinear filtering and
//! repeat addressing, and passes where `alpha · base_colour.a ≥ cutoff`. A bilinear sample is a
//! convex combination of the four texels around it, so over a micro-triangle it never leaves
//! the range of the texels of the bilinear cells the micro-triangle touches. The bake finds
//! those cells **conservatively** — the micro-triangle's corners in 16.16 fixed point, every cell
//! its outline overlaps (a separating-axis test against the cell grown by a margin), never one
//! fewer — and calls a micro-triangle opaque only where the smallest of those texels passes by
//! [`EPSILON`], transparent only where the largest fails by as much, and unknown otherwise. An
//! opaque or transparent micro-triangle is therefore one the shader would have answered the
//! same way at every point of it; only the unknown ones reach it, and it answers those exactly
//! as before. The micromap changes how fast a ray is answered, not what the answer is.
//!
//! # Subdivision
//!
//! A triangle's level is the smallest that leaves at most [`BakeSettings::unknown_share`] of its
//! micro-triangles unknown, up to a cap from its size in texels at the baked mip (a
//! micro-triangle of about a quarter of a texel, [`level_cap`]) and [`BakeSettings::max_level`].
//! A triangle whose micro-triangles all agree is not stored at all: it takes one of the four
//! **special indices** ([`FULLY_TRANSPARENT`] and the rest), which both APIs read without a
//! micromap. Identical micromaps are stored once. A model's micromaps over
//! [`BakeSettings::budget`] bytes are baked again a level coarser until they fit.
//!
//! # Determinism
//!
//! Integer and `f64` arithmetic in a fixed order, no hashing of addresses, and triangles baked
//! on the worker pool in chunks whose results are joined in triangle order
//! ([`ackee_core::tasks::par_chunks`]): one thread and many give the same bytes.

use std::collections::BTreeMap;

/// The mip the traced alpha test samples (`ray_alpha_passes` in `common/ray_scene.wgsl`, which
/// writes it as `8.0`), and so the level a micromap is baked from. The shader clamps it to a
/// texture's last level, and so does [`AlphaPlane::level_for`].
pub const RAY_ALPHA_MIP: u32 = 8;

/// The finest subdivision the bake writes: `4^9` micro-triangles a triangle. Both APIs allow
/// 12 on the hardware that has micromaps; nothing at [`RAY_ALPHA_MIP`] has texels small enough
/// to need more.
pub const MAX_LEVEL: u32 = 9;

/// How far past the cutoff a texel's alpha must be before the bake decides for the shader: one
/// eight-bit step, which covers filtering's rounding and the float multiply.
pub const EPSILON: f64 = 1.0 / 255.0;

/// The four-state format, as `VkOpacityMicromapFormatEXT` and
/// `D3D12_RAYTRACING_OPACITY_MICROMAP_FORMAT` both number it.
pub const FORMAT_4_STATE: u16 = 2;

/// Special indices (`VK_OPACITY_MICROMAP_SPECIAL_INDEX_*_EXT`,
/// `D3D12_RAYTRACING_OPACITY_MICROMAP_SPECIAL_INDEX_*`): a triangle that is all one state.
pub const FULLY_TRANSPARENT: i32 = -1;
pub const FULLY_OPAQUE: i32 = -2;
pub const FULLY_UNKNOWN_TRANSPARENT: i32 = -3;
pub const FULLY_UNKNOWN_OPAQUE: i32 = -4;

/// The side-car a cooked model's micromaps go in: `<model>.omm`.
pub const OMM_SUFFIX: &str = ".omm";
/// The side-car's first bytes.
pub const OMM_MAGIC: &[u8; 6] = b"ACKOMM";
/// The side-car's layout. A file of another version is not read.
pub const OMM_VERSION: u16 = 1;
/// The bake's own version: what it decides, given the same input. Part of every cache key and
/// written into the side-car, so a bake that changes is a cache miss rather than old answers.
pub const BAKE_VERSION: u32 = 1;

/// Fixed-point steps a texel is divided into.
const FIXED: i64 = 1 << 16;
/// How much the bake grows a bilinear cell before asking whether a micro-triangle touches it:
/// 1/256 of a texel, far more than the GPU's error in interpolating a UV.
const MARGIN: i64 = FIXED / 256;
/// Cells a micro-triangle may span before the bake stops looking and takes the whole plane's
/// range, which is the conservative answer.
const MAX_CELLS: i64 = 1 << 16;

/// The state of one micro-triangle (`VkOpacityMicromapStateEXT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum MicroState {
    Transparent = 0,
    Opaque = 1,
    UnknownTransparent = 2,
    UnknownOpaque = 3,
}

impl MicroState {
    fn from_bits(bits: u8) -> Self {
        match bits & 3 {
            0 => Self::Transparent,
            1 => Self::Opaque,
            2 => Self::UnknownTransparent,
            _ => Self::UnknownOpaque,
        }
    }

    /// Whether the traversal hands it to the shader.
    pub fn is_unknown(self) -> bool {
        matches!(self, Self::UnknownTransparent | Self::UnknownOpaque)
    }

    /// The special index of a triangle all of this state.
    pub fn special_index(self) -> i32 {
        match self {
            Self::Transparent => FULLY_TRANSPARENT,
            Self::Opaque => FULLY_OPAQUE,
            Self::UnknownTransparent => FULLY_UNKNOWN_TRANSPARENT,
            Self::UnknownOpaque => FULLY_UNKNOWN_OPAQUE,
        }
    }

    /// The state a special index stands for.
    pub fn from_special_index(index: i32) -> Option<Self> {
        match index {
            FULLY_TRANSPARENT => Some(Self::Transparent),
            FULLY_OPAQUE => Some(Self::Opaque),
            FULLY_UNKNOWN_TRANSPARENT => Some(Self::UnknownTransparent),
            FULLY_UNKNOWN_OPAQUE => Some(Self::UnknownOpaque),
            _ => None,
        }
    }
}

// --- The bird curve ------------------------------------------------------------------------------

/// One micro-triangle of a subdivided triangle, on the lattice of `2^level` steps a side: its
/// discrete barycentrics `(u, v)` (the weights of the triangle's second and third vertices, as a
/// ray hit's barycentrics are) and whether it points the way the triangle does.
///
/// An upright micro-triangle has corners `(u, v)`, `(u + 1, v)`, `(u, v + 1)`; an inverted one
/// `(u, v)`, `(u − 1, v)`, `(u, v − 1)`, in lattice steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MicroTriangle {
    pub u: u32,
    pub v: u32,
    pub upright: bool,
}

impl MicroTriangle {
    /// The three corners in lattice steps.
    pub fn corners(self) -> [[u32; 2]; 3] {
        let (u, v) = (self.u, self.v);
        match self.upright {
            true => [[u, v], [u + 1, v], [u, v + 1]],
            false => [[u, v], [u - 1, v], [u, v - 1]],
        }
    }

    /// The centroid as barycentrics `(u, v)` in `0..=1`, for a ray aimed at the middle of it.
    pub fn centroid(self, level: u32) -> [f64; 2] {
        let scale = 1.0 / f64::from(1u32 << level);
        let [a, b, c] = self.corners();
        [
            f64::from(a[0] + b[0] + c[0]) / 3.0 * scale,
            f64::from(a[1] + b[1] + c[1]) / 3.0 * scale,
        ]
    }
}

/// The even bits of `x`, packed.
fn even_bits(mut x: u32) -> u32 {
    x &= 0x5555_5555;
    x = (x | (x >> 1)) & 0x3333_3333;
    x = (x | (x >> 2)) & 0x0f0f_0f0f;
    x = (x | (x >> 4)) & 0x00ff_00ff;
    x = (x | (x >> 8)) & 0x0000_ffff;
    x
}

/// Each bit the exclusive or of itself and every bit above it, in each 16-bit half.
fn prefix_xor(mut x: u32) -> u32 {
    x ^= (x >> 1) & 0x7fff_7fff;
    x ^= (x >> 2) & 0x3fff_3fff;
    x ^= (x >> 4) & 0x0fff_0fff;
    x ^= (x >> 8) & 0x00ff_00ff;
    x
}

/// Sixteen bits spread to the even bits.
fn spread_bits(mut x: u32) -> u32 {
    x &= 0xffff;
    x = (x | (x << 8)) & 0x00ff_00ff;
    x = (x | (x << 4)) & 0x0f0f_0f0f;
    x = (x | (x << 2)) & 0x3333_3333;
    x = (x | (x << 1)) & 0x5555_5555;
    x
}

/// The micro-triangle at `index` along the bird curve of `level` (the order both APIs store a
/// micromap's states in), after the Vulkan specification's *Micromap indexing*.
pub fn micro_triangle(index: u32, level: u32) -> MicroTriangle {
    if level == 0 {
        return MicroTriangle {
            u: 0,
            v: 0,
            upright: true,
        };
    }
    let b0 = even_bits(index);
    let b1 = even_bits(index >> 1);
    let fx = prefix_xor(b0);
    let fy = prefix_xor(b0 & !b1);
    let t = fy ^ b1;
    let mask = (1u32 << level) - 1;
    let u = ((fx & !t) | (b0 & !t) | (!b0 & !fx & t)) & mask;
    let v = (fy ^ b0) & mask;
    let w = ((!fx & !t) | (b0 & !t) | (!b0 & fx & t)) & mask;
    let upright = ((u ^ v ^ w) & 1) == 1;
    match upright {
        true => MicroTriangle { u, v, upright },
        // An inverted micro-triangle is named by the lattice point its corners step back from.
        false => MicroTriangle {
            u: u + 1,
            v: v + 1,
            upright,
        },
    }
}

/// Where a micro-triangle is along the bird curve of `level`: the inverse of
/// [`micro_triangle`].
pub fn micro_triangle_index(triangle: MicroTriangle, level: u32) -> u32 {
    if level == 0 {
        return 0;
    }
    let n = 1u32 << level;
    let (u, v) = match triangle.upright {
        true => (triangle.u, triangle.v),
        false => (triangle.u - 1, triangle.v - 1),
    };
    // The third discrete coordinate: an upright micro-triangle's sum to n − 1, an inverted
    // one's to n − 2.
    let w = match triangle.upright {
        true => n - 1 - u - v,
        false => n - 2 - u - v,
    };
    let mask = n - 1;
    let b0 = !(u ^ w) & mask;
    let t = (u ^ v) & b0;
    let c = (((u & v & w) | (!u & !v & !w)) & mask) << 16;
    let f = prefix_xor(t | c) ^ u;
    let b1 = (f & !b0) | t;
    spread_bits(b0) | (spread_bits(b1) << 1)
}

/// The micro-triangle of `level` a point with barycentrics `(u, v)` falls in, as the hardware
/// finds it.
pub fn micro_triangle_at(u: f64, v: f64, level: u32) -> u32 {
    let n = f64::from(1u32 << level);
    let max = (1u32 << level) - 1;
    let iu = ((u * n).floor().max(0.0) as u32).min(max);
    let iv = ((v * n).floor().max(0.0) as u32).min(max);
    let iw = (((1.0 - u - v) * n).floor().max(0.0) as u32).min(max);
    let upright = ((iu ^ iv ^ iw) & 1) == 1 || iu + iv + iw == max;
    let triangle = match upright {
        true => MicroTriangle {
            u: iu,
            v: iv,
            upright,
        },
        false => MicroTriangle {
            u: iu + 1,
            v: iv + 1,
            upright,
        },
    };
    micro_triangle_index(triangle, level)
}

// --- Input -----------------------------------------------------------------------------------------

/// The alpha channel of the one mip level the traced alpha test samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlphaPlane {
    pub width: u32,
    pub height: u32,
    /// Row by row, one byte a texel.
    pub alpha: Vec<u8>,
}

impl AlphaPlane {
    /// The alpha of an RGBA8 level.
    pub fn from_rgba8(width: u32, height: u32, rgba8: &[u8]) -> Self {
        Self {
            width,
            height,
            alpha: rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .map(|texel| texel[3])
                .collect(),
        }
    }

    /// The level the shader samples in a texture of `levels` mips:
    /// [`RAY_ALPHA_MIP`], or the last level where there are fewer.
    pub fn level_for(levels: u32) -> u32 {
        RAY_ALPHA_MIP.min(levels.saturating_sub(1))
    }

    fn texel(&self, x: i64, y: i64) -> u8 {
        let x = x.rem_euclid(i64::from(self.width)) as usize;
        let y = y.rem_euclid(i64::from(self.height)) as usize;
        self.alpha[y * self.width as usize + x]
    }

    /// The bilinear sample at a UV with repeat addressing, as the shader takes it, in `0..=1`.
    pub fn sample(&self, u: f64, v: f64) -> f64 {
        let x = u * f64::from(self.width) - 0.5;
        let y = v * f64::from(self.height) - 0.5;
        if !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let at = |dx: i64, dy: i64| f64::from(self.texel(x0 + dx, y0 + dy)) / 255.0;
        let top = at(0, 0) * (1.0 - fx) + at(1, 0) * fx;
        let bottom = at(0, 1) * (1.0 - fx) + at(1, 1) * fx;
        top * (1.0 - fy) + bottom * fy
    }

    fn range(&self) -> (u8, u8) {
        self.alpha
            .iter()
            .fold((u8::MAX, u8::MIN), |(lo, hi), &a| (lo.min(a), hi.max(a)))
    }
}

/// One masked primitive's alpha test, as the ray scene runs it.
#[derive(Debug, Clone, Copy)]
pub struct BakeInput<'a> {
    /// The UV set the base colour map reads, a pair per vertex, exactly as the geometry arena
    /// holds them.
    pub uvs: &'a [[f32; 2]],
    /// Three a triangle.
    pub indices: &'a [u32],
    /// The base colour map's alpha at the level the shader samples; `None` where the material
    /// has no map, which the shader reads as an alpha of one.
    pub alpha: Option<&'a AlphaPlane>,
    /// `base_color.a`, which the sampled alpha is multiplied by.
    pub base_alpha: f32,
    /// The material's alpha cutoff.
    pub cutoff: f32,
}

/// How far the bake subdivides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BakeSettings {
    /// The finest level any triangle is baked at.
    pub max_level: u32,
    /// The share of a triangle's micro-triangles that may stay unknown before it is subdivided
    /// further.
    pub unknown_share: f32,
    /// The most micromap bytes one primitive keeps; past it the whole primitive is baked a
    /// level coarser until it fits.
    pub budget: usize,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            max_level: MAX_LEVEL,
            unknown_share: 0.1,
            budget: 4 << 20,
        }
    }
}

// --- Output ----------------------------------------------------------------------------------------

/// One stored micromap: where its states start in [`OpacityMicromap::data`], its level and
/// its format. Laid out as `VkMicromapTriangleEXT` and `D3D12_RAYTRACING_OPACITY_MICROMAP_DESC`
/// are, so the array is uploaded as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct MicromapDesc {
    pub offset: u32,
    pub level: u16,
    pub format: u16,
}

/// A primitive's opacity micromaps: the stored micromaps, their states, and for each triangle
/// either the micromap it uses or a special index.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpacityMicromap {
    pub descs: Vec<MicromapDesc>,
    /// Two bits a micro-triangle, the first in the lowest bits of the first byte, in bird-curve
    /// order.
    pub data: Vec<u8>,
    /// One a triangle: an index into [`Self::descs`], or a special index.
    pub indices: Vec<i32>,
}

/// What a bake came to, for logs, the cook report and `docs/perf.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MicromapStats {
    pub triangles: u32,
    /// Triangles that are all transparent, all opaque, or all unknown (special indices).
    pub fully_transparent: u32,
    pub fully_opaque: u32,
    pub fully_unknown: u32,
    /// Micromaps stored, after identical ones were merged.
    pub micromaps: u32,
    /// Micro-triangles stored, and how many of them are unknown.
    pub micro_triangles: u64,
    pub unknown: u64,
    pub bytes: usize,
    pub max_level: u32,
}

impl OpacityMicromap {
    /// The bytes one micromap of `level` holds in the four-state format.
    pub fn data_bytes(level: u32) -> usize {
        ((1usize << (2 * level)) * 2).div_ceil(8)
    }

    /// The finest level stored.
    pub fn max_level(&self) -> u32 {
        self.descs
            .iter()
            .map(|desc| u32::from(desc.level))
            .max()
            .unwrap_or(0)
    }

    /// How many stored micromaps there are of each level, finest last: what a micromap array
    /// is built from (`VkMicromapUsageEXT` in `VkMicromapBuildInfoEXT`, the histogram of
    /// `D3D12_RAYTRACING_OPACITY_MICROMAP_ARRAY_DESC`).
    pub fn histogram(&self) -> Vec<(u32, u32)> {
        let mut counts = BTreeMap::new();
        for desc in &self.descs {
            *counts.entry(u32::from(desc.level)).or_insert(0u32) += 1;
        }
        counts.into_iter().collect()
    }

    /// How many triangles use a micromap of each level: what a BLAS built over them is sized
    /// for (`VkAccelerationStructureTrianglesOpacityMicromapEXT::pUsageCounts`).
    pub fn usage(&self) -> Vec<(u32, u32)> {
        let mut counts = BTreeMap::new();
        for &index in &self.indices {
            if let Some(desc) = usize::try_from(index).ok().and_then(|i| self.descs.get(i)) {
                *counts.entry(u32::from(desc.level)).or_insert(0u32) += 1;
            }
        }
        counts.into_iter().collect()
    }

    /// The state of micro-triangle `micro` (bird-curve order) of `triangle`, and the level it
    /// is stored at (0 for a special index).
    pub fn state(&self, triangle: usize, micro: u32) -> (MicroState, u32) {
        let index = self.indices[triangle];
        if let Some(state) = MicroState::from_special_index(index) {
            return (state, 0);
        }
        let desc = self.descs[index as usize];
        let micro = micro.min((1u32 << (2 * u32::from(desc.level))) - 1) as usize;
        let byte = self.data[desc.offset as usize + micro / 4];
        (
            MicroState::from_bits(byte >> ((micro % 4) * 2)),
            u32::from(desc.level),
        )
    }

    /// The state a point with barycentrics `(u, v)` on `triangle` has: where the traversal
    /// would look it up.
    pub fn state_at(&self, triangle: usize, u: f64, v: f64) -> MicroState {
        let index = self.indices[triangle];
        if let Some(state) = MicroState::from_special_index(index) {
            return state;
        }
        let level = u32::from(self.descs[index as usize].level);
        self.state(triangle, micro_triangle_at(u, v, level)).0
    }

    pub fn stats(&self) -> MicromapStats {
        let mut stats = MicromapStats {
            triangles: self.indices.len() as u32,
            micromaps: self.descs.len() as u32,
            bytes: self.data.len(),
            max_level: self.max_level(),
            ..Default::default()
        };
        for &index in &self.indices {
            match index {
                FULLY_TRANSPARENT => stats.fully_transparent += 1,
                FULLY_OPAQUE => stats.fully_opaque += 1,
                FULLY_UNKNOWN_TRANSPARENT | FULLY_UNKNOWN_OPAQUE => stats.fully_unknown += 1,
                _ => {}
            }
        }
        for desc in &self.descs {
            let count = 1u64 << (2 * u32::from(desc.level));
            stats.micro_triangles += count;
            for micro in 0..count as usize {
                let byte = self.data[desc.offset as usize + micro / 4];
                if MicroState::from_bits(byte >> ((micro % 4) * 2)).is_unknown() {
                    stats.unknown += 1;
                }
            }
        }
        stats
    }

    /// Whether every index names a stored micromap or is special, and every stored micromap
    /// is four-state, at most [`MAX_LEVEL`], and inside the data.
    pub fn validate(&self) -> Result<(), String> {
        for desc in &self.descs {
            if desc.format != FORMAT_4_STATE {
                return Err(format!("a micromap of format {}", desc.format));
            }
            if u32::from(desc.level) > MAX_LEVEL {
                return Err(format!("a micromap of level {}", desc.level));
            }
            let end = desc.offset as usize + Self::data_bytes(u32::from(desc.level));
            if end > self.data.len() {
                return Err("a micromap past the end of the data".into());
            }
        }
        for &index in &self.indices {
            if index < FULLY_UNKNOWN_OPAQUE || index >= self.descs.len() as i32 {
                return Err(format!("a triangle names micromap {index}"));
            }
        }
        Ok(())
    }
}

// --- The bake ---------------------------------------------------------------------------------------

/// The finest level worth baking a triangle whose UV footprint covers `texels` texels² at the
/// baked mip: micro-triangles of about a quarter of a texel, `⌈½·log₂(4·texels)⌉`.
pub fn level_cap(texels: f64, max_level: u32) -> u32 {
    if !texels.is_finite() || texels <= 0.25 {
        return 0;
    }
    ((0.5 * (texels * 4.0).log2()).ceil().max(0.0) as u32).min(max_level)
}

/// A point in texel space, 16.16 fixed point, with the half-texel offset of bilinear filtering
/// already taken off: cell `(i, j)` is the square from `(i, j)` to `(i + 1, j + 1)`, whose
/// corners are the four texels a sample inside it blends.
type Fixed = [i64; 2];

/// One triangle, ready for its micro-triangles to be classified.
struct Triangle<'a> {
    uv: [[f64; 2]; 3],
    plane: Option<&'a AlphaPlane>,
    base_alpha: f64,
    cutoff: f64,
    /// The plane's whole range, for micro-triangles too large to look at cell by cell.
    range: (u8, u8),
}

impl Triangle<'_> {
    /// The UV at lattice point `(a, b)` of `n` steps a side.
    fn uv_at(&self, a: u32, b: u32, n: f64) -> [f64; 2] {
        let (s, t) = (f64::from(a) / n, f64::from(b) / n);
        let [p0, p1, p2] = self.uv;
        [
            p0[0] + s * (p1[0] - p0[0]) + t * (p2[0] - p0[0]),
            p0[1] + s * (p1[1] - p0[1]) + t * (p2[1] - p0[1]),
        ]
    }

    fn fixed(&self, plane: &AlphaPlane, uv: [f64; 2]) -> Option<Fixed> {
        let x = (uv[0] * f64::from(plane.width) - 0.5) * FIXED as f64;
        let y = (uv[1] * f64::from(plane.height) - 0.5) * FIXED as f64;
        // Far enough out that the products below could overflow, or not a number at all: the
        // shader answers those.
        const LIMIT: f64 = (1i64 << 52) as f64;
        (x.is_finite() && y.is_finite() && x.abs() < LIMIT && y.abs() < LIMIT)
            .then(|| [x.round() as i64, y.round() as i64])
    }

    /// The range of texels a sample anywhere on the micro-triangle with these corners can
    /// blend, or `None` where the bake cannot say.
    fn alpha_range(&self, plane: &AlphaPlane, corners: [Fixed; 3]) -> Option<(u8, u8)> {
        micro_alpha_range(plane, self.range, corners)
    }
}

/// The range of texels a sample anywhere on the micro-triangle with these corners (16.16
/// fixed point, the half-texel offset taken off) can blend, or `None` where no cell touches
/// it; `whole` (the plane's own range) for one too large to look at cell by cell. What a GPU
/// computes for [`bake_with_ranges`] is held to this.
pub fn micro_alpha_range(
    plane: &AlphaPlane,
    whole: (u8, u8),
    corners: [[i64; 2]; 3],
) -> Option<(u8, u8)> {
    let min_x = corners.iter().map(|c| c[0]).min()? - MARGIN;
    let max_x = corners.iter().map(|c| c[0]).max()? + MARGIN;
    let min_y = corners.iter().map(|c| c[1]).min()? - MARGIN;
    let max_y = corners.iter().map(|c| c[1]).max()? + MARGIN;
    let (x0, x1) = (min_x.div_euclid(FIXED), max_x.div_euclid(FIXED));
    let (y0, y1) = (min_y.div_euclid(FIXED), max_y.div_euclid(FIXED));
    let (columns, rows) = (x1 - x0 + 1, y1 - y0 + 1);
    // Past a whole period in both directions, every texel is in reach.
    if (columns > i64::from(plane.width) && rows > i64::from(plane.height))
        || columns * rows > MAX_CELLS
    {
        return Some(whole);
    }
    // Edges as half-planes facing the inside: a cell is apart from the triangle where all
    // four of its corners are outside one of them.
    let area = cross(corners[0], corners[1], corners[2]);
    let edges: Vec<(Fixed, Fixed)> = match area.signum() {
        0 => Vec::new(),
        sign => (0..3)
            .map(|i| {
                let (a, b) = (corners[i], corners[(i + 1) % 3]);
                match sign {
                    1 => (a, b),
                    _ => (b, a),
                }
            })
            .collect(),
    };
    let mut low = u8::MAX;
    let mut high = u8::MIN;
    let mut touched = false;
    for cy in y0..=y1 {
        for cx in x0..=x1 {
            let lo = [cx * FIXED - MARGIN, cy * FIXED - MARGIN];
            let hi = [(cx + 1) * FIXED + MARGIN, (cy + 1) * FIXED + MARGIN];
            let cell = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
            let apart = edges.iter().any(|&(a, b)| {
                // `cross(a, b, p) < 0` is outside for an edge of a counter-clockwise
                // triangle.
                cell.iter().all(|&p| cross(a, b, p) < 0)
            });
            if apart {
                continue;
            }
            touched = true;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let alpha = plane.texel(cx + dx, cy + dy);
                low = low.min(alpha);
                high = high.max(alpha);
            }
        }
    }
    // The micro-triangle is inside the box, so some cell always touches it; were rounding
    // ever to say otherwise, the shader decides.
    touched.then_some((low, high))
}

impl Triangle<'_> {
    /// The micro-triangle's state from the range of alpha it can sample, and its centroid's
    /// sample for which way an unknown one leans.
    fn classify(&self, range: Option<(u8, u8)>, centroid: [f64; 2]) -> MicroState {
        let a = self.base_alpha;
        let cutoff = self.cutoff;
        if let Some((low, high)) = range {
            let low = f64::from(low) / 255.0 * a;
            let high = f64::from(high) / 255.0 * a;
            // A cutoff at or below zero passes every sample of a non-negative alpha.
            if low >= cutoff + EPSILON || (cutoff <= 0.0 && a >= 0.0) {
                return MicroState::Opaque;
            }
            if high < cutoff - EPSILON {
                return MicroState::Transparent;
            }
        }
        let sample = self
            .plane
            .map_or(1.0, |plane| plane.sample(centroid[0], centroid[1]));
        // Which way it leans is the shader's answer at the centroid, in its single precision.
        match (sample as f32) * (a as f32) >= cutoff as f32 {
            true => MicroState::UnknownOpaque,
            false => MicroState::UnknownTransparent,
        }
    }

    /// Every micro-triangle's state at `level`, in bird-curve order.
    fn states(&self, level: u32) -> Vec<MicroState> {
        let count = 1u32 << (2 * level);
        let Some(plane) = self.plane else {
            return vec![self.plain_state(); count as usize];
        };
        self.states_with(level, |_, fixed| match fixed {
            [Some(a), Some(b), Some(c)] => self.alpha_range(plane, [a, b, c]),
            _ => None,
        })
    }

    /// With no map, the shader's alpha is exactly one, and it compares `1.0 · a ≥ cutoff` in
    /// single precision; so does this.
    fn plain_state(&self) -> MicroState {
        match self.base_alpha as f32 >= self.cutoff as f32 {
            true => MicroState::Opaque,
            false => MicroState::Transparent,
        }
    }

    /// Every micro-triangle's state at `level`, its alpha range from `range` (given its index
    /// and its corners in fixed point): the CPU's [`Self::alpha_range`], or another device's.
    fn states_with(
        &self,
        level: u32,
        mut range: impl FnMut(u32, [Option<Fixed>; 3]) -> Option<(u8, u8)>,
    ) -> Vec<MicroState> {
        let count = 1u32 << (2 * level);
        let n = f64::from(1u32 << level);
        let Some(plane) = self.plane else {
            return vec![self.plain_state(); count as usize];
        };
        (0..count)
            .map(|index| {
                let micro = micro_triangle(index, level);
                let corners = micro.corners();
                let uvs = corners.map(|[a, b]| self.uv_at(a, b, n));
                let fixed = [
                    self.fixed(plane, uvs[0]),
                    self.fixed(plane, uvs[1]),
                    self.fixed(plane, uvs[2]),
                ];
                let range = range(index, fixed);
                let centroid = [
                    (uvs[0][0] + uvs[1][0] + uvs[2][0]) / 3.0,
                    (uvs[0][1] + uvs[1][1] + uvs[2][1]) / 3.0,
                ];
                self.classify(range, centroid)
            })
            .collect()
    }

    /// The fixed-point position of every lattice point of `level` (`(a, b)` with `a + b <= n`,
    /// row by row in `b`), or `None` where one cannot be placed.
    fn lattice(&self, level: u32) -> Option<Vec<[i64; 2]>> {
        let plane = self.plane?;
        let n = 1u32 << level;
        let mut points = Vec::with_capacity(((n + 1) * (n + 2) / 2) as usize);
        for b in 0..=n {
            for a in 0..=n - b {
                points.push(self.fixed(plane, self.uv_at(a, b, f64::from(n)))?);
            }
        }
        Some(points)
    }

    /// The UV of the triangle's centroid.
    fn centroid(&self) -> [f64; 2] {
        let [p0, p1, p2] = self.uv;
        [(p0[0] + p1[0] + p2[0]) / 3.0, (p0[1] + p1[1] + p2[1]) / 3.0]
    }

    /// The triangle's footprint in texels² at the baked level.
    fn texels(&self) -> f64 {
        let Some(plane) = self.plane else {
            return 0.0;
        };
        let [p0, p1, p2] = self.uv;
        let area =
            ((p1[0] - p0[0]) * (p2[1] - p0[1]) - (p2[0] - p0[0]) * (p1[1] - p0[1])).abs() * 0.5;
        area * f64::from(plane.width) * f64::from(plane.height)
    }
}

/// `(b − a) × (p − a)`: positive where `p` is to the left of `a → b`.
fn cross(a: Fixed, b: Fixed, p: Fixed) -> i128 {
    let (ax, ay) = (i128::from(a[0]), i128::from(a[1]));
    (i128::from(b[0]) - ax) * (i128::from(p[1]) - ay)
        - (i128::from(b[1]) - ay) * (i128::from(p[0]) - ax)
}

/// One triangle's bake: its level and its states, or the one state it is all of.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Baked {
    Uniform(MicroState),
    Map { level: u32, data: Vec<u8> },
}

fn pack(states: &[MicroState]) -> Vec<u8> {
    let mut data = vec![0u8; (states.len() * 2).div_ceil(8)];
    for (index, state) in states.iter().enumerate() {
        data[index / 4] |= (*state as u8) << ((index % 4) * 2);
    }
    data
}

fn triangle<'a>(input: &BakeInput<'a>, triangle: usize) -> Triangle<'a> {
    let corner = |k: usize| -> [f64; 2] {
        let index = input.indices[triangle * 3 + k] as usize;
        input
            .uvs
            .get(index)
            .map_or([f64::NAN; 2], |uv| [f64::from(uv[0]), f64::from(uv[1])])
    };
    Triangle {
        uv: [corner(0), corner(1), corner(2)],
        plane: input.alpha,
        base_alpha: f64::from(input.base_alpha),
        cutoff: f64::from(input.cutoff),
        range: input.alpha.map_or((255, 255), AlphaPlane::range),
    }
}

fn bake_triangle(
    input: &BakeInput<'_>,
    triangle: usize,
    settings: &BakeSettings,
    cap: u32,
) -> Baked {
    let tri = self::triangle(input, triangle);
    decide(&tri, settings, cap, |level| tri.states(level))
}

/// A triangle's bake from its micro-triangles' states level by level, coarsest first, as
/// `states` gives them.
fn decide(
    tri: &Triangle<'_>,
    settings: &BakeSettings,
    cap: u32,
    mut states: impl FnMut(u32) -> Vec<MicroState>,
) -> Baked {
    let top = level_cap(tri.texels(), settings.max_level.min(MAX_LEVEL)).min(cap);
    let mut level = 0;
    loop {
        if let Some(baked) = decide_at(tri, settings, top, level, &states(level)) {
            return baked;
        }
        level += 1;
    }
}

/// A triangle's bake at `level` from its states there, or `None` to look a level finer.
fn decide_at(
    tri: &Triangle<'_>,
    settings: &BakeSettings,
    top: u32,
    level: u32,
    states: &[MicroState],
) -> Option<Baked> {
    let unknown = states.iter().filter(|state| state.is_unknown()).count();
    let first = states[0];
    if states.iter().all(|&state| state == first) && (!first.is_unknown() || level == top) {
        return Some(Baked::Uniform(first));
    }
    // Undecided everywhere at the finest level it may take: one special index rather than a
    // micromap that tells the traversal nothing.
    if unknown == states.len() && level >= top {
        return Some(Baked::Uniform(tri.classify(None, tri.centroid())));
    }
    let share = unknown as f64 / states.len() as f64;
    if share <= f64::from(settings.unknown_share) || level >= top {
        // Uniform but unknown below the cap is subdivided further, in the hope of deciding
        // some of it; at the cap it is a special index above.
        return Some(Baked::Map {
            level,
            data: pack(states),
        });
    }
    None
}

/// One triangle at one level whose micro-triangles' alpha ranges another device is asked
/// for ([`bake_with_ranges`]): the fixed-point position (16.16 texels, the half-texel offset
/// taken off) of every lattice point of the level, `(a, b)` with `a + b <= 2^level`, row by
/// row in `b`. A micro-triangle's corners are lattice points ([`micro_triangle`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeRequest {
    pub triangle: usize,
    pub level: u32,
    pub lattice: Vec<[i64; 2]>,
}

/// Each micro-triangle's alpha range in bird-curve order, `None` where no cell touches it.
pub type MicroRanges = Vec<Option<(u8, u8)>>;

/// What [`bake_with_ranges`] reads its alpha ranges from: for each request, each
/// micro-triangle's range in bird-curve order (`None` where no cell touches it), or `None` for
/// the whole request, which the CPU then computes.
pub type RangeSource<'s> = dyn FnMut(&AlphaPlane, &[RangeRequest]) -> Vec<Option<MicroRanges>> + 's;

/// The fixed-point constants the alpha range is computed with: a texel's size, the margin
/// a sample may blend past a cell and the most cells one micro-triangle is looked at by.
pub const FIXED_ONE: i64 = FIXED;
pub const FIXED_MARGIN: i64 = MARGIN;
pub const RANGE_MAX_CELLS: i64 = MAX_CELLS;

/// [`bake`] with each micro-triangle's alpha range -- the part of the bake that looks at
/// texels -- from `ranges` (Phase 57g: a GPU), level by level for every triangle still
/// undecided at once. Everything else, the lattice's fixed-point positions, each
/// micro-triangle's state from its range and which way an unknown one leans, is the CPU's,
/// so given the CPU's ranges the result is [`bake`]'s to the byte. A request `ranges` cannot
/// answer is computed on the CPU.
pub fn bake_with_ranges(
    input: &BakeInput<'_>,
    settings: &BakeSettings,
    ranges: &mut RangeSource<'_>,
) -> OpacityMicromap {
    let count = input.indices.len() / 3;
    let triangles: Vec<Triangle<'_>> = (0..count).map(|t| triangle(input, t)).collect();
    let cap = settings.max_level.min(MAX_LEVEL);
    // Every level's states each triangle reached, coarsest first.
    let mut states: Vec<Vec<Vec<MicroState>>> = vec![Vec::new(); count];
    let mut pending: Vec<usize> = (0..count).collect();
    let mut level = 0;
    while !pending.is_empty() {
        // The lattices on the worker pool; a triangle with none is the CPU's at once.
        let lattices =
            ackee_core::tasks::par_map(pending.clone(), |t| (t, triangles[t].lattice(level)));
        let mut requests = Vec::new();
        let mut on_cpu = Vec::new();
        for (t, lattice) in lattices {
            match lattice {
                Some(lattice) => requests.push(RangeRequest {
                    triangle: t,
                    level,
                    lattice,
                }),
                None => on_cpu.push(t),
            }
        }
        let answers = match (input.alpha, requests.is_empty()) {
            (Some(plane), false) => ranges(plane, &requests),
            _ => Vec::new(),
        };
        let mut work: Vec<(usize, Option<MicroRanges>)> = requests
            .into_iter()
            .map(|request| request.triangle)
            .zip(answers)
            .collect();
        work.extend(on_cpu.into_iter().map(|t| (t, None)));
        let made = ackee_core::tasks::par_map(work, |(t, answer)| {
            let tri = &triangles[t];
            let level_states = match answer {
                Some(micro) => tri.states_with(level, |index, _| micro[index as usize]),
                None => tri.states(level),
            };
            (t, level_states)
        });
        for (t, level_states) in made {
            states[t].push(level_states);
        }
        pending.retain(|&t| {
            let top = level_cap(triangles[t].texels(), cap);
            decide_at(
                &triangles[t],
                settings,
                top,
                level,
                &states[t][level as usize],
            )
            .is_none()
        });
        level += 1;
    }
    let mut cap = cap;
    loop {
        let baked = ackee_core::tasks::par_map((0..count).collect(), |t| {
            decide(&triangles[t], settings, cap, |l| {
                states[t][l as usize].clone()
            })
        });
        let micromap = assemble(baked);
        // Over budget: everything a level coarser, until it fits or is all level 0.
        if micromap.data.len() <= settings.budget || micromap.max_level() == 0 {
            return micromap;
        }
        cap = micromap.max_level() - 1;
    }
}

/// Bakes one primitive's micromaps on the worker pool. The result is the same bytes on any
/// number of threads ([`bake_serial`] is the one-thread reference).
pub fn bake(input: &BakeInput<'_>, settings: &BakeSettings) -> OpacityMicromap {
    bake_with(input, settings, true)
}

/// [`bake`] on the calling thread alone.
pub fn bake_serial(input: &BakeInput<'_>, settings: &BakeSettings) -> OpacityMicromap {
    bake_with(input, settings, false)
}

/// Triangles a worker takes at once.
const CHUNK: usize = 256;

fn bake_with(input: &BakeInput<'_>, settings: &BakeSettings, parallel: bool) -> OpacityMicromap {
    let triangles: Vec<usize> = (0..input.indices.len() / 3).collect();
    let mut cap = settings.max_level.min(MAX_LEVEL);
    loop {
        let baked: Vec<Baked> = match parallel {
            true => ackee_core::tasks::par_chunks(&triangles, CHUNK, |_, chunk| {
                chunk
                    .iter()
                    .map(|&t| bake_triangle(input, t, settings, cap))
                    .collect::<Vec<_>>()
            })
            .into_iter()
            .flatten()
            .collect(),
            false => triangles
                .iter()
                .map(|&t| bake_triangle(input, t, settings, cap))
                .collect(),
        };
        let micromap = assemble(baked);
        // Over budget: everything a level coarser, until it fits or is all level 0.
        if micromap.data.len() <= settings.budget || micromap.max_level() == 0 {
            return micromap;
        }
        cap = micromap.max_level() - 1;
    }
}

/// The stored micromaps and the triangles' indices, identical micromaps once, in the order
/// the triangles first use them.
fn assemble(baked: Vec<Baked>) -> OpacityMicromap {
    let mut micromap = OpacityMicromap::default();
    let mut stored: BTreeMap<(u32, Vec<u8>), i32> = BTreeMap::new();
    for triangle in baked {
        let index = match triangle {
            Baked::Uniform(state) => state.special_index(),
            Baked::Map { level, data } => match stored.get(&(level, data.clone())) {
                Some(&index) => index,
                None => {
                    let index = micromap.descs.len() as i32;
                    micromap.descs.push(MicromapDesc {
                        offset: micromap.data.len() as u32,
                        level: level as u16,
                        format: FORMAT_4_STATE,
                    });
                    micromap.data.extend_from_slice(&data);
                    stored.insert((level, data), index);
                    index
                }
            },
        };
        micromap.indices.push(index);
    }
    micromap
}

// --- Keys --------------------------------------------------------------------------------------------

/// FNV-1a, 64 bits: a stable hash for keys written into files.
#[derive(Debug, Clone, Copy)]
pub struct StableHash(u64);

impl Default for StableHash {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl StableHash {
    pub fn bytes(mut self, bytes: &[u8]) -> Self {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self
    }

    pub fn u32(self, value: u32) -> Self {
        self.bytes(&value.to_le_bytes())
    }

    pub fn u64(self, value: u64) -> Self {
        self.bytes(&value.to_le_bytes())
    }

    pub fn f32(self, value: f32) -> Self {
        self.u32(value.to_bits())
    }

    pub fn finish(self) -> u64 {
        self.0
    }
}

/// The hash of what a primitive's micromap was baked over: its triangles and the UV set the
/// base colour reads. A mesh whose hash differs has other triangles under the same name.
pub fn geometry_key(uvs: &[[f32; 2]], indices: &[u32]) -> u64 {
    let mut hash = StableHash::default()
        .u32(BAKE_VERSION)
        .u64(indices.len() as u64);
    for &index in indices {
        hash = hash.u32(index);
    }
    hash = hash.u64(uvs.len() as u64);
    for uv in uvs {
        hash = hash.f32(uv[0]).f32(uv[1]);
    }
    hash.finish()
}

/// What a micromap's material must still be for the micromap to be used: the alpha test's
/// inputs as the bake read them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialKey {
    /// The base colour map's size at level 0 and its number of levels; zero where there is
    /// no map. A texture uploaded at another size (a device limit, `texture_quality`) samples
    /// another level at [`RAY_ALPHA_MIP`], and its micromap is not used.
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    /// The UV set the map reads.
    pub uv_set: u32,
    pub cutoff: f32,
    pub base_alpha: f32,
    /// The hash of the alpha plane the bake read, and of everything above.
    pub hash: u64,
}

impl MaterialKey {
    /// The key of a bake over `plane`, read from a `width` × `height` texture of `levels`.
    pub fn new(
        plane: Option<&AlphaPlane>,
        size: (u32, u32, u32),
        uv_set: u32,
        cutoff: f32,
        base_alpha: f32,
    ) -> Self {
        let mut hash = StableHash::default()
            .u32(BAKE_VERSION)
            .u32(RAY_ALPHA_MIP)
            .u32(size.0)
            .u32(size.1)
            .u32(size.2)
            .u32(uv_set)
            .f32(cutoff)
            .f32(base_alpha);
        if let Some(plane) = plane {
            hash = hash.u32(plane.width).u32(plane.height).bytes(&plane.alpha);
        }
        Self {
            width: size.0,
            height: size.1,
            levels: size.2,
            uv_set,
            cutoff,
            base_alpha,
            hash: hash.finish(),
        }
    }
}

// --- The side-car ------------------------------------------------------------------------------------

/// A primitive's micromap in a side-car, with what it was baked from.
#[derive(Debug, Clone, PartialEq)]
pub struct PrimitiveMicromap {
    /// The primitive's index in its model.
    pub primitive: u32,
    pub material: MaterialKey,
    /// [`geometry_key`] of the primitive's triangles and UVs.
    pub geometry: u64,
    pub micromap: OpacityMicromap,
}

/// A model's side-car: every masked primitive's micromap, and the settings it was baked with.
#[derive(Debug, Clone, PartialEq)]
pub struct MicromapFile {
    pub bake_version: u32,
    pub alpha_mip: u32,
    pub settings: BakeSettings,
    pub primitives: Vec<PrimitiveMicromap>,
}

impl MicromapFile {
    pub fn new(settings: BakeSettings) -> Self {
        Self {
            bake_version: BAKE_VERSION,
            alpha_mip: RAY_ALPHA_MIP,
            settings,
            primitives: Vec::new(),
        }
    }

    /// Whether the file was baked the way this build bakes: an older bake's answers are not
    /// used.
    pub fn is_current(&self) -> bool {
        self.bake_version == BAKE_VERSION && self.alpha_mip == RAY_ALPHA_MIP
    }

    /// The micromap of primitive `index`, if it has one.
    pub fn primitive(&self, index: u32) -> Option<&PrimitiveMicromap> {
        self.primitives.iter().find(|p| p.primitive == index)
    }
}

/// The side-car's bytes: the header, then each primitive's keys, descriptors (8 bytes each,
/// as the APIs read them), indices (`i32`) and states, little-endian throughout.
pub fn encode(file: &MicromapFile) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(OMM_MAGIC);
    out.extend_from_slice(&OMM_VERSION.to_le_bytes());
    let put32 = |out: &mut Vec<u8>, value: u32| out.extend_from_slice(&value.to_le_bytes());
    let put64 = |out: &mut Vec<u8>, value: u64| out.extend_from_slice(&value.to_le_bytes());
    put32(&mut out, file.bake_version);
    put32(&mut out, file.alpha_mip);
    put32(&mut out, (EPSILON as f32).to_bits());
    put32(&mut out, file.settings.max_level);
    put32(&mut out, file.settings.unknown_share.to_bits());
    put64(&mut out, file.settings.budget as u64);
    put32(&mut out, file.primitives.len() as u32);
    for primitive in &file.primitives {
        let key = &primitive.material;
        put32(&mut out, primitive.primitive);
        put32(&mut out, key.width);
        put32(&mut out, key.height);
        put32(&mut out, key.levels);
        put32(&mut out, key.uv_set);
        put32(&mut out, key.cutoff.to_bits());
        put32(&mut out, key.base_alpha.to_bits());
        put64(&mut out, key.hash);
        put64(&mut out, primitive.geometry);
        let micromap = &primitive.micromap;
        put32(&mut out, micromap.indices.len() as u32);
        put32(&mut out, micromap.descs.len() as u32);
        put32(&mut out, micromap.data.len() as u32);
        let usage = micromap.usage();
        put32(&mut out, usage.len() as u32);
        for (level, count) in usage {
            put32(&mut out, level);
            put32(&mut out, count);
        }
        for desc in &micromap.descs {
            put32(&mut out, desc.offset);
            out.extend_from_slice(&desc.level.to_le_bytes());
            out.extend_from_slice(&desc.format.to_le_bytes());
        }
        for &index in &micromap.indices {
            out.extend_from_slice(&index.to_le_bytes());
        }
        out.extend_from_slice(&micromap.data);
        // Each primitive starts four-aligned.
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// Whether `bytes` start like a side-car.
pub fn is_micromap_file(bytes: &[u8]) -> bool {
    bytes.starts_with(OMM_MAGIC)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], String> {
        let end = self
            .at
            .checked_add(count)
            .filter(|&end| end <= self.bytes.len())
            .ok_or_else(|| "the side-car ends early".to_owned())?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("two bytes"),
        ))
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn count(&mut self, each: usize) -> Result<usize, String> {
        let count = self.u32()? as usize;
        // No count may promise more than the file holds.
        if count.saturating_mul(each) > self.bytes.len() - self.at {
            return Err("a count past the end of the side-car".into());
        }
        Ok(count)
    }
}

/// Reads a side-car, checking every count, offset and index against what is there.
pub fn decode(bytes: &[u8]) -> Result<MicromapFile, String> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(OMM_MAGIC.len())? != OMM_MAGIC {
        return Err("not an opacity micromap side-car".into());
    }
    let version = reader.u16()?;
    if version != OMM_VERSION {
        return Err(format!(
            "side-car version {version}, this build reads {OMM_VERSION}"
        ));
    }
    let bake_version = reader.u32()?;
    let alpha_mip = reader.u32()?;
    let _epsilon = reader.u32()?;
    let max_level = reader.u32()?;
    let unknown_share = f32::from_bits(reader.u32()?);
    let budget = reader.u64()? as usize;
    let mut file = MicromapFile {
        bake_version,
        alpha_mip,
        settings: BakeSettings {
            max_level,
            unknown_share,
            budget,
        },
        primitives: Vec::new(),
    };
    let primitives = reader.count(48)?;
    for _ in 0..primitives {
        let primitive = reader.u32()?;
        let material = MaterialKey {
            width: reader.u32()?,
            height: reader.u32()?,
            levels: reader.u32()?,
            uv_set: reader.u32()?,
            cutoff: f32::from_bits(reader.u32()?),
            base_alpha: f32::from_bits(reader.u32()?),
            hash: reader.u64()?,
        };
        let geometry = reader.u64()?;
        let triangles = reader.count(4)?;
        let descs = reader.count(8)?;
        let data = reader.count(1)?;
        let usage = reader.count(8)?;
        let mut stored_usage = Vec::with_capacity(usage);
        for _ in 0..usage {
            stored_usage.push((reader.u32()?, reader.u32()?));
        }
        let mut micromap = OpacityMicromap::default();
        for _ in 0..descs {
            micromap.descs.push(MicromapDesc {
                offset: reader.u32()?,
                level: reader.u16()?,
                format: reader.u16()?,
            });
        }
        for _ in 0..triangles {
            micromap.indices.push(reader.u32()? as i32);
        }
        micromap.data = reader.take(data)?.to_vec();
        reader.take(reader.at.next_multiple_of(4) - reader.at)?;
        micromap.validate()?;
        if micromap.usage() != stored_usage {
            return Err("a primitive's usage counts do not match its indices".into());
        }
        file.primitives.push(PrimitiveMicromap {
            primitive,
            material,
            geometry,
            micromap,
        });
    }
    if reader.at != bytes.len() {
        return Err("bytes past the end of the side-car".into());
    }
    Ok(file)
}

/// The side-car of a model: `<model>.omm`.
pub fn micromap_name(model: &str) -> String {
    format!("{model}{OMM_SUFFIX}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lattice index of `(a, b)` at a level of `n` steps: rows in `b`, each `n + 1 - b`
    /// long.
    pub(crate) fn lattice_index(a: u32, b: u32, n: u32) -> usize {
        (b * (n + 1) - b * b.saturating_sub(1) / 2 + a) as usize
    }

    /// The alpha ranges [`bake_with_ranges`] asks for, computed as the CPU computes them.
    pub(crate) fn cpu_ranges(
        plane: &AlphaPlane,
        requests: &[RangeRequest],
    ) -> Vec<Option<MicroRanges>> {
        let whole = plane.range();
        requests
            .iter()
            .map(|request| {
                let n = 1u32 << request.level;
                Some(
                    (0..1u32 << (2 * request.level))
                        .map(|index| {
                            let corners = micro_triangle(index, request.level)
                                .corners()
                                .map(|[a, b]| request.lattice[lattice_index(a, b, n)]);
                            micro_alpha_range(plane, whole, corners)
                        })
                        .collect(),
                )
            })
            .collect()
    }

    /// Leaves on a small atlas: a disc of alpha, and triangles all over it and past it.
    pub(crate) fn leaves(count: usize) -> (AlphaPlane, Vec<[f32; 2]>, Vec<u32>) {
        let size = 16u32;
        let alpha = (0..size * size)
            .map(|i| {
                let (x, y) = ((i % size) as f32 - 7.5, (i / size) as f32 - 7.5);
                (255.0 * (1.0 - ((x * x + y * y).sqrt() / 7.0)).clamp(0.0, 1.0)) as u8
            })
            .collect();
        let plane = AlphaPlane {
            width: size,
            height: size,
            alpha,
        };
        let mut state = 0x2545_f491u32;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / u32::MAX as f32
        };
        let mut uvs = Vec::new();
        for _ in 0..count {
            let (cu, cv) = (next() * 2.0 - 0.5, next() * 2.0 - 0.5);
            let scale = 0.02 + next() * next() * 1.5;
            for _ in 0..3 {
                uvs.push([cu + (next() - 0.5) * scale, cv + (next() - 0.5) * scale]);
            }
        }
        let indices = (0..uvs.len() as u32).collect();
        (plane, uvs, indices)
    }

    #[test]
    fn a_bake_with_the_cpus_ranges_is_the_bake() {
        let (plane, uvs, indices) = leaves(600);
        let input = BakeInput {
            uvs: &uvs,
            indices: &indices,
            alpha: Some(&plane),
            base_alpha: 0.9,
            cutoff: 0.5,
        };
        for settings in [
            BakeSettings::default(),
            // A budget that forces the levels down: the decisions replayed at a coarser cap.
            BakeSettings {
                budget: 2000,
                ..BakeSettings::default()
            },
        ] {
            let reference = bake(&input, &settings);
            let mut source =
                |plane: &AlphaPlane, requests: &[RangeRequest]| cpu_ranges(plane, requests);
            assert_eq!(bake_with_ranges(&input, &settings, &mut source), reference);
            // And a source that answers nothing: the CPU computes every request.
            let mut nothing =
                |_: &AlphaPlane, requests: &[RangeRequest]| vec![None; requests.len()];
            assert_eq!(bake_with_ranges(&input, &settings, &mut nothing), reference);
        }
        // No map at all.
        let plain = BakeInput {
            alpha: None,
            ..input
        };
        let mut source =
            |plane: &AlphaPlane, requests: &[RangeRequest]| cpu_ranges(plane, requests);
        assert_eq!(
            bake_with_ranges(&plain, &BakeSettings::default(), &mut source),
            bake(&plain, &BakeSettings::default())
        );
    }

    #[test]
    fn the_bird_curve_tiles_the_triangle_and_inverts() {
        for level in 0..=6u32 {
            let n = 1u32 << level;
            let count = 1u32 << (2 * level);
            let mut seen = std::collections::HashSet::new();
            for index in 0..count {
                let triangle = micro_triangle(index, level);
                for [a, b] in triangle.corners() {
                    assert!(a + b <= n, "level {level} index {index}: a corner outside");
                }
                assert!(seen.insert((triangle.u, triangle.v, triangle.upright)));
                assert_eq!(
                    micro_triangle_index(triangle, level),
                    index,
                    "level {level}"
                );
                let [u, v] = triangle.centroid(level);
                assert_eq!(micro_triangle_at(u, v, level), index, "level {level}");
            }
            assert_eq!(seen.len() as u32, count);
        }
    }

    #[test]
    fn level_one_runs_corner_middle_corner_corner() {
        let order: Vec<MicroTriangle> = (0..4).map(|i| micro_triangle(i, 1)).collect();
        assert_eq!(
            order,
            [
                MicroTriangle {
                    u: 0,
                    v: 0,
                    upright: true
                },
                MicroTriangle {
                    u: 1,
                    v: 1,
                    upright: false
                },
                MicroTriangle {
                    u: 1,
                    v: 0,
                    upright: true
                },
                MicroTriangle {
                    u: 0,
                    v: 1,
                    upright: true
                },
            ]
        );
    }

    #[test]
    fn neighbours_along_the_curve_touch() {
        // A space-filling curve: each micro-triangle shares at least a corner with the next.
        for level in 1..=5u32 {
            for index in 1..(1u32 << (2 * level)) {
                let a = micro_triangle(index - 1, level).corners();
                let b = micro_triangle(index, level).corners();
                assert!(
                    a.iter().any(|p| b.contains(p)),
                    "level {level} index {index}"
                );
            }
        }
    }

    fn quad() -> (Vec<[f32; 2]>, Vec<u32>) {
        (
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            vec![0, 1, 2, 0, 2, 3],
        )
    }

    fn plane(width: u32, height: u32, mut f: impl FnMut(u32, u32) -> u8) -> AlphaPlane {
        let mut alpha = Vec::new();
        for y in 0..height {
            for x in 0..width {
                alpha.push(f(x, y));
            }
        }
        AlphaPlane {
            width,
            height,
            alpha,
        }
    }

    #[test]
    fn uniform_triangles_take_special_indices() {
        let (uvs, indices) = quad();
        let settings = BakeSettings::default();
        let solid = plane(4, 4, |_, _| 255);
        let clear = plane(4, 4, |_, _| 0);
        let edge = plane(4, 4, |_, _| 128);
        let bake = |plane: Option<&AlphaPlane>, cutoff: f32| {
            super::bake(
                &BakeInput {
                    uvs: &uvs,
                    indices: &indices,
                    alpha: plane,
                    base_alpha: 1.0,
                    cutoff,
                },
                &settings,
            )
        };
        assert_eq!(bake(Some(&solid), 0.5).indices, [FULLY_OPAQUE; 2]);
        assert_eq!(bake(Some(&clear), 0.5).indices, [FULLY_TRANSPARENT; 2]);
        // Exactly at the cutoff: the shader is asked, everywhere.
        let undecided = bake(Some(&edge), 128.0 / 255.0);
        assert_eq!(undecided.indices, [FULLY_UNKNOWN_OPAQUE; 2]);
        assert!(undecided.descs.is_empty() && undecided.data.is_empty());
        // No map: the base colour's alpha against the cutoff.
        assert_eq!(bake(None, 0.5).indices, [FULLY_OPAQUE; 2]);
        let faded = super::bake(
            &BakeInput {
                uvs: &uvs,
                indices: &indices,
                alpha: None,
                base_alpha: 0.25,
                cutoff: 0.5,
            },
            &settings,
        );
        assert_eq!(faded.indices, [FULLY_TRANSPARENT; 2]);
    }

    /// A deterministic pseudo-random sequence, so the property test is the same every run.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }

        fn unit(&mut self) -> f64 {
            self.next() as f64 / (1u64 << 31) as f64
        }
    }

    /// A leaf-like alpha: a disc of opaque texels with a soft edge, and noise.
    fn leaf(size: u32, seed: u64) -> AlphaPlane {
        let mut random = Lcg(seed);
        plane(size, size, |x, y| {
            let dx = (f64::from(x) + 0.5) / f64::from(size) - 0.5;
            let dy = (f64::from(y) + 0.5) / f64::from(size) - 0.5;
            let r = (dx * dx + dy * dy).sqrt();
            let base = ((0.45 - r) * 8.0 + 0.5).clamp(0.0, 1.0);
            let noise = random.unit() * 0.2 - 0.1;
            ((base + noise).clamp(0.0, 1.0) * 255.0).round() as u8
        })
    }

    /// A fan of triangles over UV space, some tiling past the unit square.
    fn fan(seed: u64, count: usize) -> (Vec<[f32; 2]>, Vec<u32>) {
        let mut random = Lcg(seed);
        let mut uvs = Vec::new();
        let mut indices = Vec::new();
        for _ in 0..count {
            let base = uvs.len() as u32;
            let (cx, cy) = (random.unit() * 3.0 - 1.0, random.unit() * 3.0 - 1.0);
            for _ in 0..3 {
                uvs.push([
                    (cx + random.unit() * 0.6 - 0.3) as f32,
                    (cy + random.unit() * 0.6 - 0.3) as f32,
                ]);
            }
            indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
        (uvs, indices)
    }

    /// The bake is conservative: at 100,000 random points on random triangles, a point the
    /// micromap calls opaque passes the shader's alpha test and one it calls transparent
    /// fails it.
    #[test]
    fn decided_micro_triangles_agree_with_the_alpha_test_everywhere() {
        let alpha = leaf(16, 7);
        let (uvs, indices) = fan(11, 200);
        let input = BakeInput {
            uvs: &uvs,
            indices: &indices,
            alpha: Some(&alpha),
            base_alpha: 0.9,
            cutoff: 0.5,
        };
        let micromap = bake(&input, &BakeSettings::default());
        micromap.validate().unwrap();
        let stats = micromap.stats();
        assert!(stats.micromaps > 0, "{stats:?}");
        let mut random = Lcg(3);
        let mut decided = 0;
        for _ in 0..100_000 {
            let triangle = (random.next() % 200) as usize;
            let (mut u, mut v) = (random.unit(), random.unit());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let corner = |k: usize| uvs[indices[triangle * 3 + k] as usize];
            let (p0, p1, p2) = (corner(0), corner(1), corner(2));
            let at = |i: usize| {
                f64::from(p0[i]) + u * f64::from(p1[i] - p0[i]) + v * f64::from(p2[i] - p0[i])
            };
            let sample = alpha.sample(at(0), at(1)) * 0.9;
            match micromap.state_at(triangle, u, v) {
                MicroState::Opaque => {
                    decided += 1;
                    assert!(sample >= 0.5, "opaque at {sample}");
                }
                MicroState::Transparent => {
                    decided += 1;
                    assert!(sample < 0.5, "transparent at {sample}");
                }
                _ => {}
            }
        }
        // And it decides most of it, or it is no use.
        assert!(decided > 50_000, "decided {decided} of 100,000");
    }

    #[test]
    fn one_thread_and_many_bake_the_same_bytes() {
        let alpha = leaf(32, 5);
        let (uvs, indices) = fan(13, 3000);
        let input = BakeInput {
            uvs: &uvs,
            indices: &indices,
            alpha: Some(&alpha),
            base_alpha: 1.0,
            cutoff: 0.4,
        };
        let settings = BakeSettings::default();
        assert_eq!(bake(&input, &settings), bake_serial(&input, &settings));
    }

    #[test]
    fn the_bake_is_what_it_was() {
        // A golden hash of the side-car for a fixed input: a change to what the bake decides
        // shows here, and is a reason to bump BAKE_VERSION.
        let alpha = leaf(16, 9);
        let (uvs, indices) = fan(17, 64);
        let input = BakeInput {
            uvs: &uvs,
            indices: &indices,
            alpha: Some(&alpha),
            base_alpha: 1.0,
            cutoff: 0.5,
        };
        let mut file = MicromapFile::new(BakeSettings::default());
        file.primitives.push(PrimitiveMicromap {
            primitive: 0,
            material: MaterialKey::new(Some(&alpha), (4096, 4096, 13), 0, 0.5, 1.0),
            geometry: geometry_key(&uvs, &indices),
            micromap: bake(&input, &BakeSettings::default()),
        });
        let hash = StableHash::default().bytes(&encode(&file)).finish();
        assert_eq!(hash, 0xc13c_cecc_53bb_4b96, "golden hash {hash:#018x}");
    }

    #[test]
    fn identical_micromaps_are_stored_once() {
        // Two quads over the same UVs: the second's triangles reuse the first's micromaps.
        let alpha = leaf(8, 1);
        let (mut uvs, mut indices) = quad();
        uvs.extend_from_within(..);
        indices.extend([4, 5, 6, 4, 6, 7]);
        let micromap = bake(
            &BakeInput {
                uvs: &uvs,
                indices: &indices,
                alpha: Some(&alpha),
                base_alpha: 1.0,
                cutoff: 0.5,
            },
            &BakeSettings::default(),
        );
        assert_eq!(micromap.indices[..2], micromap.indices[2..]);
        assert!(micromap.descs.len() <= 2);
    }

    #[test]
    fn a_budget_coarsens_the_bake() {
        let alpha = leaf(64, 2);
        let (uvs, indices) = fan(19, 50);
        let input = BakeInput {
            uvs: &uvs,
            indices: &indices,
            alpha: Some(&alpha),
            base_alpha: 1.0,
            cutoff: 0.5,
        };
        let fine = bake(&input, &BakeSettings::default());
        let budget = fine.data.len() / 3;
        let coarse = bake(
            &input,
            &BakeSettings {
                budget,
                ..BakeSettings::default()
            },
        );
        assert!(coarse.data.len() <= budget || coarse.max_level() == 0);
        assert!(coarse.max_level() < fine.max_level());
    }

    #[test]
    fn the_side_car_round_trips_and_refuses_damage() {
        let alpha = leaf(16, 4);
        let (uvs, indices) = fan(23, 40);
        let micromap = bake(
            &BakeInput {
                uvs: &uvs,
                indices: &indices,
                alpha: Some(&alpha),
                base_alpha: 1.0,
                cutoff: 0.5,
            },
            &BakeSettings::default(),
        );
        let mut file = MicromapFile::new(BakeSettings::default());
        for primitive in [0, 3] {
            file.primitives.push(PrimitiveMicromap {
                primitive,
                material: MaterialKey::new(Some(&alpha), (1024, 1024, 11), 1, 0.5, 1.0),
                geometry: geometry_key(&uvs, &indices),
                micromap: micromap.clone(),
            });
        }
        let bytes = encode(&file);
        assert!(is_micromap_file(&bytes));
        assert_eq!(decode(&bytes).unwrap(), file);
        assert!(decode(&bytes[..bytes.len() - 1]).is_err());
        let mut long = bytes.clone();
        long.extend_from_slice(&[0; 4]);
        assert!(decode(&long).is_err());
        let mut versioned = bytes.clone();
        versioned[6] ^= 0xff;
        assert!(decode(&versioned).is_err());
        // An index past the micromaps it may name.
        let mut damaged = file.clone();
        damaged.primitives[0].micromap.indices[0] = 1_000;
        assert!(decode(&encode(&damaged)).is_err());
    }

    #[test]
    fn the_shaders_mip_is_clamped_to_the_texture() {
        assert_eq!(AlphaPlane::level_for(13), RAY_ALPHA_MIP);
        assert_eq!(AlphaPlane::level_for(9), 8);
        assert_eq!(AlphaPlane::level_for(5), 4);
        assert_eq!(AlphaPlane::level_for(1), 0);
    }

    #[test]
    fn the_level_follows_texel_density() {
        assert_eq!(level_cap(0.1, MAX_LEVEL), 0);
        assert_eq!(level_cap(1.0, MAX_LEVEL), 1);
        assert_eq!(level_cap(16.0, MAX_LEVEL), 3);
        assert_eq!(level_cap(1.0e12, MAX_LEVEL), MAX_LEVEL);
        assert_eq!(level_cap(f64::NAN, MAX_LEVEL), 0);
    }
}
