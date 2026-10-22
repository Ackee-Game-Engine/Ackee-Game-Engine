//! Baking a terrain's sky-exposure and puddle map.
//!
//! The question is the simplest one a bake can ask: standing on this square metre of ground,
//! how much of the sky can I see? Rain that falls on a cell that can see none of it never
//! arrives, and snow never settles there, so this one number is what keeps the ground under a
//! roof dry while the yard outside it floods.
//!
//! **The rays.** Each cell fires [`SkyExposureSettings::rays`] rays from
//! [`SkyExposureSettings::eye_height`] above the ground, cosine-weighted about straight up --
//! cosine-weighted because rain and light both arrive mostly from overhead, and a ray grazing
//! the horizon says much less about a cell than one straight above it. The directions are a
//! Hammersley set rotated by a per-cell offset drawn from SplitMix64 seeded by the cell's
//! index, so the bake is the same on one thread or twenty and the same on two runs. A ray that
//! travels [`SkyExposureSettings::max_distance`] without hitting anything has reached the sky.
//!
//! **What occludes.** The scene's static meshes, exactly as the light bake gathers them, plus
//! the terrain itself so that a cliff shades the valley under it. The terrain goes in coarsely
//! -- a mesh at about [`OCCLUDER_SPACING`] metres rather than at its own cell size, because
//! sky visibility is a low-frequency quantity and a two-kilometre terrain at its own
//! resolution would be eight million triangles -- and each coarse vertex takes the *lowest* of
//! the fine heights around it, so the coarse ground never rises above the point a ray starts
//! from. A coarse terrain that sat above the fine one would shadow every cell with itself.
//!
//! **The puddles.** No rays: a cell holds water where the ground is flat enough
//! ([`SkyExposureSettings::puddle_slope_degrees`]) *and* lies at least
//! [`SkyExposureSettings::puddle_margin`] metres below the *mean* of the ground on a ring
//! [`SkyExposureSettings::puddle_ring`] cells out. That is a dish written down -- a flat cell
//! the ground around it leans into -- and it is the mean rather than the ring's minimum on
//! purpose: in a smooth bowl only the single lowest cell is below *every* point of its ring,
//! which would make every puddle one cell wide. The mean is the discrete Laplacian, so a ramp
//! and a ridge both answer no and only a dish answers yes. The mask is blurred once so a
//! puddle's edge is not a cell's edge.

use ackee_asset::sky_exposure::{MAX_SKY_EXPOSURE_CELLS, SkyExposure};
use ackee_scene::format::SceneFile;
use ackee_terrain::{TerrainLayout, TerrainQuery, TileSource};
use glam::Vec3;
use rayon::prelude::*;

use crate::bvh::{Bvh, Triangle};
use crate::tracer::{Rng, cosine_hemisphere};

/// Metres a cell, for a terrain up to [`COARSE_ABOVE_EXTENT`] across.
pub const DEFAULT_CELL_SIZE: f32 = 1.0;
/// Metres a cell for a terrain wider than [`COARSE_ABOVE_EXTENT`]: two bytes a cell at one
/// metre is eight megabytes for two kilometres, and thirty-two for four, which is where a map
/// stops being cheap enough to keep resident.
pub const COARSE_CELL_SIZE: f32 = 2.0;
/// Terrains wider or deeper than this bake at [`COARSE_CELL_SIZE`].
pub const COARSE_ABOVE_EXTENT: f32 = 4000.0;
/// About how far apart the coarse terrain occluder's vertices stand, in metres.
pub const OCCLUDER_SPACING: f32 = 4.0;

/// What a sky-exposure bake costs and how picky it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyExposureSettings {
    /// Metres a cell, or 0 to choose from the terrain's extent (see [`DEFAULT_CELL_SIZE`]).
    pub cell_size: f32,
    /// Rays a cell.
    pub rays: u32,
    /// A ray this long that has hit nothing has reached the sky.
    pub max_distance: f32,
    /// Rays start this far above the ground.
    pub eye_height: f32,
    /// Seeds the per-cell SplitMix64 streams.
    pub seed: u64,
    /// Ground steeper than this holds no water.
    pub puddle_slope_degrees: f32,
    /// How far out, in cells, the ring a hollow has to lie below the mean of.
    pub puddle_ring: u32,
    /// How far below that ring's mean ground, in metres, a cell has to lie.
    pub puddle_margin: f32,
}

impl Default for SkyExposureSettings {
    fn default() -> Self {
        Self {
            cell_size: 0.0,
            rays: 32,
            max_distance: 200.0,
            eye_height: 0.3,
            seed: 0x00ac_ee21,
            puddle_slope_degrees: 8.0,
            puddle_ring: 3,
            puddle_margin: 0.05,
        }
    }
}

/// The terrain a map is baked over: where its entity stands and the tiles to read heights from.
///
/// `source` is anything the terrain crate can query -- a whole [`ackee_terrain::TerrainAsset`]
/// in the cook, a streamer's loaded tiles in a test. Cells over a hole, or over a tile the
/// source does not have, bake as open sky with no puddle: there is no ground there to wet.
#[derive(Debug, Clone, Copy)]
pub struct TerrainTarget<'a, S: ?Sized> {
    /// The terrain entity's world position; heights are measured up from its Y.
    pub origin: Vec3,
    pub layout: TerrainLayout,
    pub source: &'a S,
}

/// Bakes a terrain's sky-exposure map with the default settings.
pub fn bake_sky_exposure<S: TileSource + ?Sized>(
    scene: &SceneFile,
    asset_root: &std::path::Path,
    terrain: &TerrainTarget<'_, S>,
) -> Result<SkyExposure, String> {
    bake_sky_exposure_with(scene, asset_root, terrain, &SkyExposureSettings::default())
}

/// [`bake_sky_exposure`] with the settings spelled out. Prefabs are resolved here, so a scene
/// straight off disk is what to pass.
pub fn bake_sky_exposure_with<S: TileSource + ?Sized>(
    scene: &SceneFile,
    asset_root: &std::path::Path,
    terrain: &TerrainTarget<'_, S>,
    settings: &SkyExposureSettings,
) -> Result<SkyExposure, String> {
    let scene = scene
        .resolve_prefabs(asset_root)
        .map_err(|e| e.to_string())?;
    let mut triangles = crate::scene::gather_triangles(&scene, asset_root)?;
    terrain_occluders(terrain, &mut triangles);
    Ok(bake_over(&Bvh::new(triangles), terrain, settings))
}

/// The bake itself, over occluders somebody else gathered. The renderer's tests and the
/// engine's build their own handful of triangles rather than a scene file.
pub fn bake_over<S: TileSource + ?Sized>(
    occluders: &Bvh,
    terrain: &TerrainTarget<'_, S>,
    settings: &SkyExposureSettings,
) -> SkyExposure {
    let cells = Cells::of(terrain, settings);
    // On the engine's pool rather than rayon's global one, and seeded per cell, so the map is
    // the same however many threads bake it (the same bargain `tracer` strikes).
    let rays = settings.rays.max(1);
    let exposure: Vec<u8> = ackee_core::tasks::install(|| {
        (0..cells.ground.len())
            .into_par_iter()
            .map(|index| {
                let mut open = 0u32;
                let traced = cells.for_each_ray(index, settings, |from, direction| {
                    if !occluders.occluded(from, direction, settings.max_distance) {
                        open += 1;
                    }
                });
                match traced {
                    // No ground: nothing to shade, and the map says open sky.
                    false => u8::MAX,
                    true => quantized(open, rays),
                }
            })
            .collect()
    });
    cells.finish(exposure, settings)
}

/// The cells of a bake and the ground under each: what both devices trace from.
pub(crate) struct Cells {
    pub(crate) size: (u32, u32),
    origin: [f32; 2],
    cell_size: f32,
    /// The ground's height and its normal's up component under each cell, `None` where there
    /// is no ground.
    pub(crate) ground: Vec<Option<(f32, f32)>>,
    /// The terrain entity's height, which the ground's heights are measured up from.
    base: f32,
}

impl Cells {
    pub(crate) fn of<S: TileSource + ?Sized>(
        terrain: &TerrainTarget<'_, S>,
        settings: &SkyExposureSettings,
    ) -> Self {
        let layout = terrain.layout;
        let [width, depth] = layout.extent();
        let cell_size = match settings.cell_size {
            size if size > 0.0 => size,
            _ if width.max(depth) > COARSE_ABOVE_EXTENT => COARSE_CELL_SIZE,
            _ => DEFAULT_CELL_SIZE,
        };
        let cells =
            |extent: f32| ((extent / cell_size).ceil() as u32).clamp(1, MAX_SKY_EXPOSURE_CELLS);
        let size = (cells(width), cells(depth));
        let origin = [
            terrain.origin.x - width / 2.0,
            terrain.origin.z - depth / 2.0,
        ];
        let query = TerrainQuery::new(layout, terrain.source);
        let count = size.0 as usize * size.1 as usize;
        // The ground under every cell first: the heights the rays start from and the slopes the
        // puddle mask reads, in one pass, so neither has to query the terrain twice.
        let ground: Vec<Option<(f32, f32)>> = (0..count)
            .map(|index| {
                let (x, z) = (index as u32 % size.0, index as u32 / size.0);
                let (px, pz) = cell_centre(origin, cell_size, x, z);
                let (lx, lz) = (px - terrain.origin.x, pz - terrain.origin.z);
                let height = query.height_at(lx, lz)?;
                let up = query.normal_at(lx, lz).map_or(1.0, |n| n.y);
                Some((height, up))
            })
            .collect();
        Self {
            size,
            origin,
            cell_size,
            ground,
            base: terrain.origin.y,
        }
    }

    /// Calls `ray` with the point a cell's rays start from and each ray's direction, in order:
    /// `false`, and no rays, for a cell with no ground under it.
    pub(crate) fn for_each_ray(
        &self,
        index: usize,
        settings: &SkyExposureSettings,
        mut ray: impl FnMut(Vec3, Vec3),
    ) -> bool {
        let Some((height, _)) = self.ground[index] else {
            return false;
        };
        let (x, z) = (index as u32 % self.size.0, index as u32 / self.size.0);
        let (px, pz) = cell_centre(self.origin, self.cell_size, x, z);
        let from = Vec3::new(px, self.base + height + settings.eye_height.max(0.0), pz);
        let mut rng =
            Rng::new(settings.seed ^ (index as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let (offset_u, offset_v) = (rng.next_f32(), rng.next_f32());
        let rays = settings.rays.max(1);
        for i in 0..rays {
            let u = fract((i as f32 + 0.5) / rays as f32 + offset_u);
            let v = fract(radical_inverse_2(i) + offset_v);
            ray(from, cosine_hemisphere(Vec3::Y, u, v));
        }
        true
    }

    /// The map, from each cell's exposure.
    pub(crate) fn finish(self, exposure: Vec<u8>, settings: &SkyExposureSettings) -> SkyExposure {
        SkyExposure {
            origin: self.origin,
            cell_size: self.cell_size,
            size: self.size,
            exposure,
            puddle: puddle_mask(&self.ground, self.size, settings),
        }
    }
}

/// A cell's exposure byte from how many of its rays reached the sky.
pub(crate) fn quantized(open: u32, rays: u32) -> u8 {
    ((open as f32 / rays as f32) * 255.0).round() as u8
}

/// Where cell `(x, z)` is centred in the world, on the ground plane.
fn cell_centre(origin: [f32; 2], cell_size: f32, x: u32, z: u32) -> (f32, f32) {
    (
        origin[0] + (x as f32 + 0.5) * cell_size,
        origin[1] + (z as f32 + 0.5) * cell_size,
    )
}

fn fract(v: f32) -> f32 {
    v - v.floor()
}

/// The base-2 radical inverse (van der Corput), which is the second dimension of a Hammersley
/// set.
fn radical_inverse_2(index: u32) -> f32 {
    (index.reverse_bits() as f32) * 2.328_306_4e-10
}

/// The puddle mask: flat cells lying below the ring around them, blurred once.
fn puddle_mask(
    ground: &[Option<(f32, f32)>],
    size: (u32, u32),
    settings: &SkyExposureSettings,
) -> Vec<u8> {
    let flat = settings.puddle_slope_degrees.to_radians().cos();
    let ring = settings.puddle_ring.max(1) as i32;
    let (w, d) = (size.0 as i32, size.1 as i32);
    let height = |x: i32, z: i32| -> Option<f32> {
        (x >= 0 && z >= 0 && x < w && z < d)
            .then(|| ground[(z * w + x) as usize])
            .flatten()
            .map(|(h, _)| h)
    };
    let mut mask: Vec<u8> = (0..ground.len())
        .map(|index| {
            let Some((h, up)) = ground[index] else {
                return 0;
            };
            if up < flat {
                return 0;
            }
            let (x, z) = (index as i32 % w, index as i32 / w);
            // The eight compass points of the ring. A cell whose ring leaves the terrain is
            // judged on the neighbours it has; one with none at all is not a hollow.
            let mut total = 0.0;
            let mut found = 0u32;
            for (dx, dz) in [
                (-ring, -ring),
                (0, -ring),
                (ring, -ring),
                (-ring, 0),
                (ring, 0),
                (-ring, ring),
                (0, ring),
                (ring, ring),
            ] {
                if let Some(neighbour) = height(x + dx, z + dz) {
                    total += neighbour;
                    found += 1;
                }
            }
            let mean = total / found.max(1) as f32;
            u8::from(found > 0 && h <= mean - settings.puddle_margin) * u8::MAX
        })
        .collect();
    blur(&mut mask, size);
    mask
}

/// One 3 × 3 box blur, clamped at the edges, in integer arithmetic so it is the same
/// everywhere.
fn blur(mask: &mut [u8], size: (u32, u32)) {
    let (w, d) = (size.0 as i32, size.1 as i32);
    let source = mask.to_vec();
    for z in 0..d {
        for x in 0..w {
            let mut total = 0u32;
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let sx = (x + dx).clamp(0, w - 1);
                    let sz = (z + dz).clamp(0, d - 1);
                    total += u32::from(source[(sz * w + sx) as usize]);
                }
            }
            mask[(z * w + x) as usize] = (total / 9) as u8;
        }
    }
}

/// Appends the terrain as a coarse triangle mesh (see the module docs for why it is coarse and
/// why each vertex takes the lowest ground around it).
pub fn terrain_occluders<S: TileSource + ?Sized>(
    terrain: &TerrainTarget<'_, S>,
    out: &mut Vec<Triangle>,
) {
    let layout = terrain.layout;
    let [width, depth] = layout.extent();
    let spacing = OCCLUDER_SPACING.max(layout.cell_size());
    let nodes = |extent: f32| ((extent / spacing).ceil() as usize).max(1) + 1;
    let (nx, nz) = (nodes(width), nodes(depth));
    if nx.saturating_mul(nz) > MAX_SKY_EXPOSURE_CELLS as usize * MAX_SKY_EXPOSURE_CELLS as usize {
        return;
    }
    let query = TerrainQuery::new(layout, terrain.source);
    let half = spacing / 2.0;
    // Node heights, lowest of the point and the four half-a-spacing neighbours.
    let node = |i: usize, j: usize| -> Option<Vec3> {
        let lx = (-width / 2.0 + i as f32 * spacing).min(width / 2.0);
        let lz = (-depth / 2.0 + j as f32 * spacing).min(depth / 2.0);
        let mut lowest = query.height_at(lx, lz)?;
        for (dx, dz) in [(-half, 0.0), (half, 0.0), (0.0, -half), (0.0, half)] {
            if let Some(h) = query.height_at(lx + dx, lz + dz) {
                lowest = lowest.min(h);
            }
        }
        Some(terrain.origin + Vec3::new(lx, lowest, lz))
    };
    let mut row: Vec<Option<Vec3>> = (0..nx).map(|i| node(i, 0)).collect();
    for j in 1..nz {
        let next: Vec<Option<Vec3>> = (0..nx).map(|i| node(i, j)).collect();
        for i in 1..nx {
            // A quad only goes in when all four of its corners are ground; a hole in the
            // terrain is a hole in the occluder too, which is what lets the sky through it.
            let (Some(a), Some(b), Some(c), Some(d)) = (row[i - 1], row[i], next[i - 1], next[i])
            else {
                continue;
            };
            out.push(Triangle {
                a,
                b: c,
                c: b,
                material: 0,
            });
            out.push(Triangle {
                a: b,
                b: c,
                c: d,
                material: 0,
            });
        }
        row = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_terrain::{TerrainAsset, TerrainLayer};

    /// A one-tile terrain 64 m across, flat at height zero.
    fn flat() -> TerrainAsset {
        TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |_, _| 0)
    }

    fn layout() -> TerrainLayout {
        TerrainLayout {
            tiles: (1, 1),
            world_size: 64.0,
            height_scale: 32.0,
        }
    }

    /// A shed at the middle of the terrain: four walls and a roof, `side` metres square and
    /// `height` tall, standing on the ground with no floor. Ground inside it sees no sky at
    /// all, which is the case the surface grid has to get exactly right.
    fn shed(side: f32, height: f32) -> Vec<Triangle> {
        let h = side / 2.0;
        let quad = |a: Vec3, b: Vec3, c: Vec3, d: Vec3| {
            [
                Triangle {
                    a,
                    b,
                    c,
                    material: 0,
                },
                Triangle {
                    a,
                    b: c,
                    c: d,
                    material: 0,
                },
            ]
        };
        let mut out = Vec::new();
        out.extend(quad(
            Vec3::new(-h, height, -h),
            Vec3::new(h, height, -h),
            Vec3::new(h, height, h),
            Vec3::new(-h, height, h),
        ));
        for (nx, nz) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let (ax, az) = (h * nx - h * nz, h * nz - h * nx);
            let (bx, bz) = (h * nx + h * nz, h * nz + h * nx);
            out.extend(quad(
                Vec3::new(ax, 0.0, az),
                Vec3::new(bx, 0.0, bz),
                Vec3::new(bx, height, bz),
                Vec3::new(ax, height, az),
            ));
        }
        out
    }

    #[test]
    fn a_shed_shades_the_ground_inside_it_and_nothing_else() {
        let terrain = flat();
        let target = TerrainTarget {
            origin: Vec3::ZERO,
            layout: layout(),
            source: &terrain,
        };
        let settings = SkyExposureSettings {
            cell_size: 1.0,
            ..Default::default()
        };
        let bvh = Bvh::new(shed(8.0, 3.0));
        let map = bake_over(&bvh, &target, &settings);
        assert_eq!(map.size, (64, 64));
        assert_eq!(map.cells(), map.exposure.len());
        assert_eq!(map.exposure_at(0.0, 0.0), 0.0);
        assert!(map.exposure_at(28.0, 28.0) > 0.95);
    }

    #[test]
    fn the_bake_repeats() {
        let terrain = flat();
        let target = TerrainTarget {
            origin: Vec3::ZERO,
            layout: layout(),
            source: &terrain,
        };
        let settings = SkyExposureSettings {
            cell_size: 2.0,
            ..Default::default()
        };
        let bvh = Bvh::new(shed(8.0, 3.0));
        assert_eq!(
            bake_over(&bvh, &target, &settings),
            bake_over(&bvh, &target, &settings)
        );
    }

    /// A hollow in an otherwise flat field is a puddle; the flat around it is not.
    #[test]
    fn a_hollow_is_a_puddle_and_the_flat_around_it_is_not() {
        // A dip 12 m across and half a metre deep, at the middle of the tile.
        let terrain =
            TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("grass")], |x, z| {
                let (dx, dz) = (x as f32 - 128.0, z as f32 - 128.0);
                let distance = (dx * dx + dz * dz).sqrt() * 0.25;
                // A paraboloid, so the bottom is genuinely flat rather than a cone's point.
                let inside = (distance / 6.0).min(1.0);
                let dip = (1.0 - inside * inside) * 0.5;
                // 32 m of height scale over 65535 steps: 2048 steps is a metre.
                (2048.0 - dip * 2048.0) as u16
            });
        let target = TerrainTarget {
            origin: Vec3::ZERO,
            layout: layout(),
            source: &terrain,
        };
        let map = bake_over(
            &Bvh::new(Vec::new()),
            &target,
            &SkyExposureSettings {
                cell_size: 1.0,
                ..Default::default()
            },
        );
        assert!(map.puddle_at(0.0, 0.0) > 0.9, "{}", map.puddle_at(0.0, 0.0));
        assert_eq!(map.puddle_at(20.0, 20.0), 0.0);
    }
}
