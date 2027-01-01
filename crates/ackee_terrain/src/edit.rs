//! Changing a terrain while the game runs (runtime terraforming, ABI 1.55, ADR 0155): sculpting
//! a circle of ground, levelling it along a path (a road's bed, with sloped shoulders), painting
//! a splat layer, and clearing trees and grass, on a [`TerrainStreamer`]'s tiles.
//!
//! Every edit works on the terrain's whole vertex grid, as the editor's brushes do, so a vertex
//! on an edge two tiles share changes in both. A tile an edit touches is taken out of the
//! streamer, changed and given back as an override ([`TerrainStreamer::take_for_edit`]), so
//! height queries answer with the new ground at once, and the change outlives the tile's
//! eviction. Drawing, colliders and foliage catch up at the end of the frame, from the tiles
//! [`TerrainEdits`] collects.
//!
//! Positions are in the terrain's own space: metres from its centre along X and Z, heights in
//! metres above its entity.

use std::collections::HashMap;

use ackee_core::math::Vec3;
use ackee_ecs::Entity;

use crate::tile::MAX_LAYERS;
use crate::{CELL_RESOLUTION, TerrainLayout, TerrainStreamer, TileData, TileRect, TreeInstance};

/// What a sculpt does to the ground in its circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SculptTool {
    /// Lifts it by `amount` metres at the centre.
    Raise,
    /// Sinks it by `amount` metres at the centre.
    Lower,
    /// Blends it toward the mean of its neighbours by `amount` (0 to 1).
    Smooth,
    /// Blends it toward `target` metres by `amount` (0 to 1; 1 sets it).
    Flatten,
    /// Adds value noise of up to `amount` metres, `noise_size` metres across.
    Noise,
}

/// What an edit clears from the ground it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Clearing {
    /// Painted trees standing there are removed.
    pub trees: bool,
    /// Grass density there drops to zero.
    pub grass: bool,
}

/// A circular sculpt.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sculpt {
    pub tool: SculptTool,
    /// The centre, X and Z in the terrain's space.
    pub center: (f64, f64),
    /// Metres to the edge of the circle.
    pub radius: f32,
    /// The part of the radius (0 to 1) at full strength; beyond it the effect eases out.
    pub hardness: f32,
    pub amount: f32,
    /// [`SculptTool::Flatten`]'s height above the terrain's entity, in metres.
    pub target: f32,
    /// [`SculptTool::Noise`]'s feature size in metres.
    pub noise_size: f32,
    pub seed: u32,
    pub clear: Clearing,
}

/// Ground levelled along a path: across `width` it takes the path's height, and over
/// `falloff` metres either side it eases back to the ground that was there.
#[derive(Debug, Clone, PartialEq)]
pub struct PathFlatten {
    /// The path's points: X and Z in the terrain's space, Y the height above its entity.
    pub points: Vec<Vec3>,
    pub width: f32,
    pub falloff: f32,
    /// Trees and grass are cleared across the width and the inner half of the falloff.
    pub clear: Clearing,
}

/// A splat layer painted in a circle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paint {
    /// The layer's index in the manifest.
    pub layer: usize,
    pub center: (f64, f64),
    pub radius: f32,
    pub hardness: f32,
    /// How much of the layer is laid on at the centre (0 to 1; 1 covers the ground in it).
    pub amount: f32,
}

/// Each tile an edit changed, with the rectangle of its vertices it changed.
pub type Changed = Vec<((u32, u32), TileRect)>;

/// The tiles changed since the end of the last frame, by terrain entity: what the engine gives
/// the GPU, physics and foliage again (a world resource).
#[derive(Debug, Default)]
pub struct TerrainEdits {
    pending: HashMap<(Entity, (u32, u32)), TileRect>,
}

impl TerrainEdits {
    /// Notes what an edit of terrain `entity` changed.
    pub fn note(&mut self, entity: Entity, changed: &Changed) {
        for &(tile, rect) in changed {
            let entry = self.pending.entry((entity, tile)).or_insert(rect);
            *entry = entry.union(&rect);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Everything noted, emptied, in tile order per terrain.
    pub fn take(&mut self) -> Vec<(Entity, (u32, u32), TileRect)> {
        let mut all: Vec<_> = self
            .pending
            .drain()
            .map(|((entity, tile), rect)| (entity, tile, rect))
            .collect();
        all.sort_by_key(|(entity, tile, _)| (entity.to_bits(), tile.1, tile.0));
        all
    }
}

/// How much of an effect reaches `distance` metres from its centre: all of it within
/// `hardness` of the radius, easing to none at the radius.
pub fn falloff(distance: f32, radius: f32, hardness: f32) -> f32 {
    let inner = radius * hardness.clamp(0.0, 1.0);
    if distance <= inner {
        return 1.0;
    }
    if distance >= radius {
        return 0.0;
    }
    let t = (distance - inner) / (radius - inner).max(1e-6);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Sculpts a terrain. Empty when the circle misses its ground.
pub fn sculpt(stream: &mut TerrainStreamer, sculpt: &Sculpt) -> Changed {
    let mut grid = Grid::new(stream);
    let radius = sculpt.radius.max(grid.cell);
    let Some(rect) = grid.rect_around(sculpt.center, radius) else {
        return Vec::new();
    };
    let center = grid.to_grid(sculpt.center);
    let cell = grid.cell;
    let distance = |gx: u32, gz: u32| grid_distance(gx as f32, gz as f32, center, cell);
    let per_meter = grid.samples_per_meter;
    let amount = sculpt.amount;
    let blend = amount.clamp(0.0, 1.0);
    let target = sculpt.target * per_meter;
    let mut updates = Vec::new();
    for (gx, gz) in rect.vertices() {
        let w = falloff(distance(gx, gz), radius, sculpt.hardness);
        if w <= 0.0 {
            continue;
        }
        let Some(h) = grid.height(gx, gz) else {
            continue;
        };
        let h = f32::from(h);
        let new = match sculpt.tool {
            SculptTool::Raise => h + w * amount * per_meter,
            SculptTool::Lower => h - w * amount * per_meter,
            SculptTool::Flatten => h + (target - h) * w * blend,
            SculptTool::Smooth => {
                let (mut sum, mut count) = (0.0f32, 0.0f32);
                for (nx, nz) in grid.neighbours(gx, gz) {
                    if let Some(n) = grid.height(nx, nz) {
                        sum += f32::from(n);
                        count += 1.0;
                    }
                }
                h + (sum / count.max(1.0) - h) * w * blend
            }
            SculptTool::Noise => {
                let size = sculpt.noise_size.max(1e-3);
                let n = value_noise(
                    gx as f32 * cell / size,
                    gz as f32 * cell / size,
                    u64::from(sculpt.seed),
                );
                h + n * w * amount * per_meter
            }
        };
        updates.push((gx, gz, to_sample(new)));
    }
    for (gx, gz, h) in updates {
        grid.set_height(gx, gz, h);
    }
    grid.clear(rect, sculpt.clear, |x, z| {
        grid_distance(x, z, center, cell) < radius
    });
    grid.finish()
}

/// Levels a terrain along a path. Empty when the path misses its ground or has no points.
pub fn flatten_path(stream: &mut TerrainStreamer, path: &PathFlatten) -> Changed {
    let Some(&first) = path.points.first() else {
        return Vec::new();
    };
    let mut grid = Grid::new(stream);
    let half = (path.width * 0.5).max(0.0);
    let falloff_width = path.falloff.max(0.0);
    let reach = (half + falloff_width).max(grid.cell);
    // The nearest point of the path to each vertex near it: its distance and height there.
    let mut nearest: HashMap<(u32, u32), (f32, f32)> = HashMap::new();
    let mut whole: Option<GridRect> = None;
    let segments: Vec<(Vec3, Vec3)> = if path.points.len() == 1 {
        vec![(first, first)]
    } else {
        path.points
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .collect()
    };
    for (a, b) in segments {
        let (ga, gb) = (
            grid.to_grid((f64::from(a.x), f64::from(a.z))),
            grid.to_grid((f64::from(b.x), f64::from(b.z))),
        );
        let lo = (f64::from(a.x.min(b.x)), f64::from(a.z.min(b.z)));
        let hi = (f64::from(a.x.max(b.x)), f64::from(a.z.max(b.z)));
        let Some(rect) = grid.rect_between(lo, hi, reach) else {
            continue;
        };
        whole = Some(whole.map_or(rect, |w| w.union(rect)));
        let (dx, dz) = (gb.0 - ga.0, gb.1 - ga.1);
        let length_squared = dx * dx + dz * dz;
        for (gx, gz) in rect.vertices() {
            let (px, pz) = (gx as f32, gz as f32);
            let t = if length_squared > 0.0 {
                (((px - ga.0) * dx + (pz - ga.1) * dz) / length_squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let on = (ga.0 + dx * t, ga.1 + dz * t);
            let distance = grid_distance(px, pz, on, grid.cell);
            if distance >= reach {
                continue;
            }
            let height = a.y + (b.y - a.y) * t;
            let best = nearest.entry((gx, gz)).or_insert((f32::INFINITY, height));
            if distance < best.0 {
                *best = (distance, height);
            }
        }
    }
    let Some(whole) = whole else {
        return Vec::new();
    };
    let per_meter = grid.samples_per_meter;
    let mut updates = Vec::new();
    for (&(gx, gz), &(distance, height)) in &nearest {
        let w = if distance <= half {
            1.0
        } else {
            falloff(distance - half, falloff_width.max(1e-6), 0.0)
        };
        if w <= 0.0 {
            continue;
        }
        let Some(h) = grid.height(gx, gz) else {
            continue;
        };
        let h = f32::from(h);
        updates.push((gx, gz, to_sample(h + (height * per_meter - h) * w)));
    }
    // In grid order, so the result is the same whatever order the map gave.
    updates.sort_unstable_by_key(|&(gx, gz, _)| (gz, gx));
    for (gx, gz, h) in updates {
        grid.set_height(gx, gz, h);
    }
    let cleared = half + falloff_width * 0.5;
    let points: Vec<(f32, f32)> = path
        .points
        .iter()
        .map(|p| grid.to_grid((f64::from(p.x), f64::from(p.z))))
        .collect();
    let cell = grid.cell;
    grid.clear(whole, path.clear, |x, z| {
        distance_to_polyline(x, z, &points, cell) < cleared
    });
    grid.finish()
}

/// A turned rectangle of ground given new heights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plot {
    /// Its middle, X and Z in the terrain's space.
    pub center: (f64, f64),
    /// Metres along its own X and Z.
    pub size: (f32, f32),
    /// Its turn about Y, in radians.
    pub yaw: f32,
    /// Metres outside it over which it eases into the ground that is there.
    pub falloff: f32,
    /// Cleared on it and the inner half of the falloff.
    pub clear: Clearing,
}

impl Plot {
    /// A point of the terrain's space, from its middle along its own X and Z.
    pub fn local(&self, x: f64, z: f64) -> (f32, f32) {
        let (dx, dz) = ((x - self.center.0) as f32, (z - self.center.1) as f32);
        let (sin, cos) = (libm::sinf(self.yaw), libm::cosf(self.yaw));
        (dx * cos - dz * sin, dx * sin + dz * cos)
    }

    /// The other way: a point of its own, in the terrain's space.
    pub fn place(&self, u: f32, v: f32) -> (f64, f64) {
        let (sin, cos) = (libm::sinf(self.yaw), libm::cosf(self.yaw));
        (
            self.center.0 + f64::from(u * cos + v * sin),
            self.center.1 + f64::from(v * cos - u * sin),
        )
    }
}

/// Gives the ground of `plot` the height (over the terrain's entity) that `height` says for each
/// point of it, from 0 to 1 across its X and Z.
pub fn reshape(
    stream: &mut TerrainStreamer,
    plot: &Plot,
    height: impl Fn(f32, f32) -> f32,
) -> Changed {
    let mut grid = Grid::new(stream);
    let half = (plot.size.0.max(0.0) * 0.5, plot.size.1.max(0.0) * 0.5);
    let ease = plot.falloff.max(0.0);
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(u, v)| plot.place(u * half.0, v * half.1));
    let lo = corners.iter().fold((f64::INFINITY, f64::INFINITY), |a, b| {
        (a.0.min(b.0), a.1.min(b.1))
    });
    let hi = corners
        .iter()
        .fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |a, b| {
            (a.0.max(b.0), a.1.max(b.1))
        });
    let Some(rect) = grid.rect_between(lo, hi, ease.max(grid.cell)) else {
        return Vec::new();
    };
    let per_meter = grid.samples_per_meter;
    // How far outside the plot a grid point is, and where on it the nearest of it is.
    let on = |grid: &Grid<'_>, x: f32, z: f32| {
        let (px, pz) = grid.grid_point(x, z);
        let (u, v) = plot.local(f64::from(px), f64::from(pz));
        let (cu, cv) = (u.clamp(-half.0, half.0), v.clamp(-half.1, half.1));
        let away = libm::sqrtf((u - cu) * (u - cu) + (v - cv) * (v - cv));
        (away, cu, cv)
    };
    for (gx, gz) in rect.vertices() {
        let (away, u, v) = on(&grid, gx as f32, gz as f32);
        // A plot's edge is between vertices: those within half a cell are on it.
        let away = (away - grid.cell * 0.5).max(0.0);
        let w = match away <= 0.0 {
            true => 1.0,
            false => falloff(away, ease.max(1e-6), 0.0),
        };
        if w <= 0.0 {
            continue;
        }
        let share = |at: f32, half: f32| match half > 0.0 {
            true => at / (2.0 * half) + 0.5,
            false => 0.5,
        };
        let to = height(share(u, half.0), share(v, half.1)) * per_meter;
        if let Some(h) = grid.height(gx, gz) {
            let now = to_sample(f32::from(h) + (to - f32::from(h)) * w);
            if now != h {
                grid.set_height(gx, gz, now);
            }
        }
    }
    let [width, depth] = grid.layout.extent().map(|v| v / 2.0);
    let cell = grid.cell;
    grid.clear(rect, plot.clear, |x, z| {
        let (px, pz) = (x * cell - width, z * cell - depth);
        let (u, v) = plot.local(f64::from(px), f64::from(pz));
        let (du, dv) = ((u.abs() - half.0).max(0.0), (v.abs() - half.1).max(0.0));
        du * du + dv * dv <= (ease * 0.5) * (ease * 0.5)
    });
    grid.finish()
}

/// Paints a splat layer. Empty when the circle misses the ground or the layer is not one of
/// the terrain's.
pub fn paint(stream: &mut TerrainStreamer, paint: &Paint) -> Changed {
    if paint.layer >= stream.manifest().layers.len().min(MAX_LAYERS) {
        return Vec::new();
    }
    let mut grid = Grid::new(stream);
    let radius = paint.radius.max(grid.cell);
    let Some(rect) = grid.rect_around(paint.center, radius) else {
        return Vec::new();
    };
    let center = grid.to_grid(paint.center);
    let cell = grid.cell;
    let rate = paint.amount.clamp(0.0, 1.0);
    let layer = paint.layer;
    let mut updates = Vec::new();
    for (gx, gz) in rect.vertices() {
        let w = falloff(
            grid_distance(gx as f32, gz as f32, center, cell),
            radius,
            paint.hardness,
        );
        if w <= 0.0 {
            continue;
        }
        let Some(weights) = grid.splat(gx, gz) else {
            continue;
        };
        updates.push((gx, gz, painted(weights, layer, w * rate)));
    }
    for (gx, gz, weights) in updates {
        grid.set_splat(gx, gz, weights);
    }
    grid.finish()
}

/// Cuts holes in the cells whose centre is within `radius` metres of `center`, clearing their
/// trees and grass, or with `hole` false fills the holes there. What changed: empty when every
/// cell already was so, and off the ground. A radius under a cell reaches the cell under the
/// centre.
pub fn set_holes(
    stream: &mut TerrainStreamer,
    center: (f64, f64),
    radius: f32,
    hole: bool,
) -> Changed {
    let mut grid = Grid::new(stream);
    let radius = radius.max(grid.cell * 0.71);
    let Some(rect) = grid.rect_around(center, radius) else {
        return Vec::new();
    };
    let middle = grid.to_grid(center);
    let cell = grid.cell;
    let cells: Vec<(u32, u32)> = rect
        .vertices()
        .filter(|&(gx, gz)| grid_distance(gx as f32 + 0.5, gz as f32 + 0.5, middle, cell) < radius)
        .collect();
    grid.set_cells(&cells, hole);
    grid.finish()
}

/// Takes the trees and grass off each of `cells` (columns and rows over the whole terrain).
pub fn clear_cells(stream: &mut TerrainStreamer, cells: &[(u32, u32)]) -> Changed {
    let mut grid = Grid::new(stream);
    for &cell in cells {
        grid.clear_cell(cell);
    }
    grid.finish()
}

/// Makes each of `cells` (columns and rows over the whole terrain) a hole, clearing its trees
/// and grass, or fills it. What changed, and which of the cells were not already so.
pub fn set_hole_cells(
    stream: &mut TerrainStreamer,
    cells: &[(u32, u32)],
    hole: bool,
) -> (Changed, Vec<(u32, u32)>) {
    let mut grid = Grid::new(stream);
    let mut flipped = grid.set_cells(cells, hole);
    flipped.sort_unstable_by_key(|&(gx, gz)| (gz, gx));
    (grid.finish(), flipped)
}

/// How much of the terrain the camera sees through, 0 (none) to 1 (all of it): the underground
/// view (a world resource, ABI 1.60).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TerrainXray(pub f32);

/// Splat weights with `amount` (0 to 1) more of `layer`, the others scaled down to make room,
/// summing to 255 as the editor's brush leaves them.
fn painted(weights: [u8; MAX_LAYERS], layer: usize, amount: f32) -> [u8; MAX_LAYERS] {
    let mut weights = weights.map(f32::from);
    let total: f32 = weights.iter().sum();
    if total <= 0.0 {
        weights[0] = 255.0;
    } else {
        weights.iter_mut().for_each(|v| *v *= 255.0 / total);
    }
    let laid = (weights[layer] + amount * 255.0).min(255.0);
    let others = 255.0 - weights[layer];
    let remaining = 255.0 - laid;
    for (index, value) in weights.iter_mut().enumerate() {
        *value = if index == layer {
            laid
        } else if others > 0.0 {
            *value * remaining / others
        } else {
            0.0
        };
    }
    weights.map(|v| v.round().clamp(0.0, 255.0) as u8)
}

fn to_sample(height: f32) -> u16 {
    height.round().clamp(0.0, 65535.0) as u16
}

/// Metres between two grid points.
fn grid_distance(x: f32, z: f32, to: (f32, f32), cell: f32) -> f32 {
    ((x - to.0).powi(2) + (z - to.1).powi(2)).sqrt() * cell
}

/// Metres from a grid point to a polyline of grid points.
fn distance_to_polyline(x: f32, z: f32, points: &[(f32, f32)], cell: f32) -> f32 {
    if points.len() == 1 {
        return grid_distance(x, z, points[0], cell);
    }
    points
        .windows(2)
        .map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dz) = (b.0 - a.0, b.1 - a.1);
            let length_squared = dx * dx + dz * dz;
            let t = if length_squared > 0.0 {
                (((x - a.0) * dx + (z - a.1) * dz) / length_squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            grid_distance(x, z, (a.0 + dx * t, a.1 + dz * t), cell)
        })
        .fold(f32::INFINITY, f32::min)
}

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Smooth value noise from -1 to 1, two octaves (the editor's noise brush draws the same kind).
fn value_noise(x: f32, z: f32, seed: u64) -> f32 {
    let lattice = |x: i64, z: i64, seed: u64| {
        let hash = mix(seed
            ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ mix((z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)));
        (mix(hash) >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    };
    let octave = |x: f32, z: f32, seed: u64| {
        let (x0, z0) = (x.floor(), z.floor());
        let (fx, fz) = (x - x0, z - z0);
        let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
        let corner = |dx: i64, dz: i64| lattice(x0 as i64 + dx, z0 as i64 + dz, seed);
        let top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * sx;
        let bottom = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * sx;
        top + (bottom - top) * sz
    };
    0.65 * octave(x, z, seed) + 0.35 * octave(x * 2.0 + 17.3, z * 2.0 - 9.1, seed ^ 0x5bd1)
}

/// A rectangle of the terrain's vertices, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridRect {
    x0: u32,
    z0: u32,
    x1: u32,
    z1: u32,
}

impl GridRect {
    fn vertices(self) -> impl Iterator<Item = (u32, u32)> {
        (self.z0..=self.z1).flat_map(move |gz| (self.x0..=self.x1).map(move |gx| (gx, gz)))
    }

    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            z0: self.z0.min(other.z0),
            x1: self.x1.max(other.x1),
            z1: self.z1.max(other.z1),
        }
    }
}

/// The terrain's vertex grid over the streamer's tiles, taking each tile out the first time an
/// edit reads it and giving every one back when it ends.
pub(crate) struct Grid<'s> {
    stream: &'s mut TerrainStreamer,
    layout: TerrainLayout,
    /// Metres between vertices.
    pub(crate) cell: f32,
    samples_per_meter: f32,
    /// Vertices along X and Z.
    vertices: (u32, u32),
    /// Tiles taken, `None` where the terrain lacks the tile.
    tiles: HashMap<(u32, u32), Option<TileData>>,
    changed: HashMap<(u32, u32), TileRect>,
    /// The vertices that may be changed, `[x0, z0, x1, z1]`; all of them for `None`.
    area: Option<[f32; 4]>,
}

impl<'s> Grid<'s> {
    pub(crate) fn new(stream: &'s mut TerrainStreamer) -> Self {
        let layout = *stream.layout();
        Self {
            stream,
            layout,
            cell: layout.cell_size(),
            samples_per_meter: f32::from(u16::MAX) / layout.height_scale.max(1e-3),
            vertices: (
                layout.tiles.0 * CELL_RESOLUTION + 1,
                layout.tiles.1 * CELL_RESOLUTION + 1,
            ),
            tiles: HashMap::new(),
            changed: HashMap::new(),
            area: None,
        }
        .within_area()
    }

    /// Takes up the part of the terrain its streamer lets be edited, in vertices.
    fn within_area(mut self) -> Self {
        self.area = self.stream.edit_area().map(|(lo, hi)| {
            let (lo, hi) = (self.to_grid(lo), self.to_grid(hi));
            [lo.0, lo.1, hi.0, hi.1]
        });
        self
    }

    /// Whether a point in grid coordinates may be edited.
    fn may_edit(&self, x: f32, z: f32) -> bool {
        self.area
            .is_none_or(|[x0, z0, x1, z1]| x >= x0 && z >= z0 && x <= x1 && z <= z1)
    }

    /// A grid point in the terrain's space: [`Grid::to_grid`] the other way.
    pub(crate) fn grid_point(&self, x: f32, z: f32) -> (f32, f32) {
        let [width, depth] = self.layout.extent();
        (x * self.cell - width / 2.0, z * self.cell - depth / 2.0)
    }

    /// A point in the terrain's space in grid coordinates (vertices from the −X−Z corner).
    pub(crate) fn to_grid(&self, (x, z): (f64, f64)) -> (f32, f32) {
        let [width, depth] = self.layout.extent().map(f64::from);
        let cell = f64::from(self.cell);
        (
            ((x + width / 2.0) / cell) as f32,
            ((z + depth / 2.0) / cell) as f32,
        )
    }

    /// The vertices within `reach` metres of the box from `lo` to `hi`, clipped to the grid.
    fn rect_between(&self, lo: (f64, f64), hi: (f64, f64), reach: f32) -> Option<GridRect> {
        let (lo, hi) = (self.to_grid(lo), self.to_grid(hi));
        let reach = reach / self.cell;
        let (max_x, max_z) = (
            i64::from(self.vertices.0 - 1),
            i64::from(self.vertices.1 - 1),
        );
        let x0 = ((lo.0 - reach).floor() as i64).max(0);
        let z0 = ((lo.1 - reach).floor() as i64).max(0);
        let x1 = ((hi.0 + reach).ceil() as i64).min(max_x);
        let z1 = ((hi.1 + reach).ceil() as i64).min(max_z);
        (x0 <= x1 && z0 <= z1).then_some(GridRect {
            x0: x0 as u32,
            z0: z0 as u32,
            x1: x1 as u32,
            z1: z1 as u32,
        })
    }

    fn rect_around(&self, center: (f64, f64), radius: f32) -> Option<GridRect> {
        self.rect_between(center, center, radius)
    }

    /// The tiles along one axis holding vertex `g`, with its index in each: one, or two on an
    /// edge tiles share.
    fn holders(g: u32, tiles: u32) -> impl Iterator<Item = (u32, u32)> {
        let (tile, index) = (g / CELL_RESOLUTION, g % CELL_RESOLUTION);
        let own = (tile < tiles).then_some((tile, index));
        let before = (index == 0 && tile > 0).then(|| (tile - 1, CELL_RESOLUTION));
        own.into_iter().chain(before)
    }

    /// The tile holding vertex `g` that queries read it from, and its index there.
    fn primary(g: u32, tiles: u32) -> (u32, u32) {
        let tile = (g / CELL_RESOLUTION).min(tiles - 1);
        (tile, g - tile * CELL_RESOLUTION)
    }

    fn tile(&mut self, tile: (u32, u32)) -> Option<&mut TileData> {
        let stream = &mut *self.stream;
        self.tiles
            .entry(tile)
            .or_insert_with(|| stream.take_for_edit(tile.0, tile.1))
            .as_mut()
    }

    fn vertex<T>(
        &mut self,
        gx: u32,
        gz: u32,
        read: impl Fn(&TileData, u32, u32) -> T,
    ) -> Option<T> {
        let (tiles_x, tiles_z) = self.layout.tiles;
        let (tx, c) = Self::primary(gx, tiles_x);
        let (tz, r) = Self::primary(gz, tiles_z);
        self.tile((tx, tz)).map(|tile| read(tile, c, r))
    }

    fn height(&mut self, gx: u32, gz: u32) -> Option<u16> {
        self.vertex(gx, gz, |tile, c, r| tile.height(c, r))
    }

    fn splat(&mut self, gx: u32, gz: u32) -> Option<[u8; MAX_LAYERS]> {
        self.vertex(gx, gz, |tile, c, r| tile.splat(c, r))
    }

    /// The ground's height in metres at a point in grid coordinates, whether or not its cell is
    /// a hole, split into triangles as the height queries split it. `None` off the terrain.
    pub(crate) fn ground(&mut self, x: f32, z: f32) -> Option<f32> {
        let (c, r) = self.cell_at(x, z)?;
        let (u, v) = (x - c as f32, z - r as f32);
        let [h00, h01, h10, h11] = self.cell_corners(c, r)?;
        Some(if u + v <= 1.0 {
            h00 + u * (h01 - h00) + v * (h10 - h00)
        } else {
            h11 + (1.0 - u) * (h10 - h11) + (1.0 - v) * (h01 - h11)
        })
    }

    /// The cell under a point in grid coordinates.
    pub(crate) fn cell_at(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        let (w, d) = (self.vertices.0 - 1, self.vertices.1 - 1);
        (x >= 0.0 && z >= 0.0 && x <= w as f32 && z <= d as f32)
            .then(|| ((x as u32).min(w - 1), (z as u32).min(d - 1)))
    }

    /// A cell's corner heights in metres: `[−X−Z, +X−Z, −X+Z, +X+Z]`.
    pub(crate) fn cell_corners(&mut self, c: u32, r: u32) -> Option<[f32; 4]> {
        let scale = self.samples_per_meter.recip();
        let mut h = |c, r| self.height(c, r).map(|h| f32::from(h) * scale);
        Some([h(c, r)?, h(c + 1, r)?, h(c, r + 1)?, h(c + 1, r + 1)?])
    }

    /// Makes `cells` holes, clearing what grows there, or fills them. Cells off the terrain are
    /// passed over. Which were not already so.
    fn set_cells(&mut self, cells: &[(u32, u32)], hole: bool) -> Vec<(u32, u32)> {
        let (w, d) = (self.vertices.0 - 1, self.vertices.1 - 1);
        let mut by_tile: HashMap<(u32, u32), Vec<(u32, u32)>> = HashMap::new();
        for &(gx, gz) in cells {
            if gx < w && gz < d && self.may_edit(gx as f32 + 0.5, gz as f32 + 0.5) {
                by_tile
                    .entry((gx / CELL_RESOLUTION, gz / CELL_RESOLUTION))
                    .or_default()
                    .push((gx % CELL_RESOLUTION, gz % CELL_RESOLUTION));
            }
        }
        let mut flipped = Vec::new();
        for (at, cells) in by_tile {
            let Some(tile) = self.tile(at) else {
                continue;
            };
            let mut touched = Vec::new();
            for (c, r) in cells {
                let mut changed = tile.is_hole(c, r) != hole;
                if changed {
                    flipped.push((at.0 * CELL_RESOLUTION + c, at.1 * CELL_RESOLUTION + r));
                }
                tile.set_hole(c, r, hole);
                if hole && tile.density(c, r) != 0 {
                    tile.set_density(c, r, 0);
                    changed = true;
                }
                if changed {
                    touched.push((c, r));
                }
            }
            if hole && !touched.is_empty() && !tile.trees().is_empty() {
                let cut: std::collections::HashSet<(u32, u32)> = touched.iter().copied().collect();
                let kept: Vec<TreeInstance> = tile
                    .trees()
                    .iter()
                    .copied()
                    .filter(|tree| !cut.contains(&(tree.column as u32, tree.row as u32)))
                    .collect();
                if kept.len() != tile.trees().len() {
                    tile.set_trees(kept);
                }
            }
            for (c, r) in touched {
                // The cell's four vertices: the rectangle the GPU takes is of vertices.
                self.mark(at, c, r, 2, 2);
            }
        }
        flipped
    }

    /// Takes the trees and grass off a cell, if it is on the terrain and loaded.
    fn clear_cell(&mut self, (gx, gz): (u32, u32)) {
        if !self.may_edit(gx as f32 + 0.5, gz as f32 + 0.5) {
            return;
        }
        let at = (gx / CELL_RESOLUTION, gz / CELL_RESOLUTION);
        let (c, r) = (gx % CELL_RESOLUTION, gz % CELL_RESOLUTION);
        let Some(tile) = self.tile(at) else {
            return;
        };
        let on_it = |tree: &TreeInstance| (tree.column as u32, tree.row as u32) == (c, r);
        let trees = tile.trees().iter().any(on_it);
        if trees {
            let kept: Vec<TreeInstance> =
                tile.trees().iter().copied().filter(|t| !on_it(t)).collect();
            tile.set_trees(kept);
        }
        if trees || tile.density(c, r) != 0 {
            tile.set_density(c, r, 0);
            self.mark(at, c, r, 2, 2);
        }
    }

    fn neighbours(&self, gx: u32, gz: u32) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (vx, vz) = self.vertices;
        (-1i64..=1)
            .flat_map(|dz| (-1i64..=1).map(move |dx| (dx, dz)))
            .map(move |(dx, dz)| (i64::from(gx) + dx, i64::from(gz) + dz))
            .filter(move |&(x, z)| x >= 0 && z >= 0 && x < i64::from(vx) && z < i64::from(vz))
            .map(|(x, z)| (x as u32, z as u32))
    }

    /// Changes vertex `(gx, gz)` in every tile holding it.
    fn set_vertex(&mut self, gx: u32, gz: u32, change: impl Fn(&mut TileData, u32, u32)) {
        if !self.may_edit(gx as f32, gz as f32) {
            return;
        }
        let (tiles_x, tiles_z) = self.layout.tiles;
        for (tz, r) in Self::holders(gz, tiles_z) {
            for (tx, c) in Self::holders(gx, tiles_x) {
                if let Some(tile) = self.tile((tx, tz)) {
                    change(tile, c, r);
                    self.mark((tx, tz), c, r, 1, 1);
                }
            }
        }
    }

    fn set_height(&mut self, gx: u32, gz: u32, height: u16) {
        self.set_vertex(gx, gz, |tile, c, r| tile.set_height(c, r, height));
    }

    fn set_splat(&mut self, gx: u32, gz: u32, weights: [u8; MAX_LAYERS]) {
        self.set_vertex(gx, gz, |tile, c, r| tile.set_splat(c, r, weights));
    }

    fn mark(&mut self, tile: (u32, u32), column: u32, row: u32, width: u32, height: u32) {
        let rect = TileRect {
            column,
            row,
            width,
            height,
        };
        let entry = self.changed.entry(tile).or_insert(rect);
        *entry = entry.union(&rect);
    }

    /// Clears what `clear` asks for over `rect`, where `inside` (a grid point) holds: trees
    /// standing there and the grass density of cells whose centre is there.
    fn clear(&mut self, rect: GridRect, clear: Clearing, inside: impl Fn(f32, f32) -> bool) {
        if !clear.trees && !clear.grass {
            return;
        }
        let area = self.area;
        let inside = |x: f32, z: f32| {
            area.is_none_or(|[x0, z0, x1, z1]| x >= x0 && z >= z0 && x <= x1 && z <= z1)
                && inside(x, z)
        };
        let (tiles_x, tiles_z) = self.layout.tiles;
        let first = (rect.x0 / CELL_RESOLUTION, rect.z0 / CELL_RESOLUTION);
        let last = (
            (rect.x1 / CELL_RESOLUTION).min(tiles_x - 1),
            (rect.z1 / CELL_RESOLUTION).min(tiles_z - 1),
        );
        for tz in first.1..=last.1 {
            for tx in first.0..=last.0 {
                let base = ((tx * CELL_RESOLUTION) as f32, (tz * CELL_RESOLUTION) as f32);
                let Some(tile) = self.tile((tx, tz)) else {
                    continue;
                };
                let mut touched = false;
                if clear.trees && !tile.trees().is_empty() {
                    let kept: Vec<TreeInstance> = tile
                        .trees()
                        .iter()
                        .copied()
                        .filter(|tree| !inside(base.0 + tree.column, base.1 + tree.row))
                        .collect();
                    if kept.len() != tile.trees().len() {
                        tile.set_trees(kept);
                        touched = true;
                    }
                }
                if clear.grass {
                    // This tile's cells within the rectangle.
                    let local = |g0: u32, g1: u32, b: u32| {
                        let start = g0.saturating_sub(b).min(CELL_RESOLUTION - 1);
                        let end = (g1.saturating_sub(b)).min(CELL_RESOLUTION - 1);
                        start..=end
                    };
                    let (bx, bz) = (tx * CELL_RESOLUTION, tz * CELL_RESOLUTION);
                    for r in local(rect.z0, rect.z1, bz) {
                        for c in local(rect.x0, rect.x1, bx) {
                            if tile.density(c, r) != 0
                                && inside(base.0 + c as f32 + 0.5, base.1 + r as f32 + 0.5)
                            {
                                tile.set_density(c, r, 0);
                                touched = true;
                            }
                        }
                    }
                }
                if touched {
                    let column = rect.x0.saturating_sub(tx * CELL_RESOLUTION);
                    let row = rect.z0.saturating_sub(tz * CELL_RESOLUTION);
                    let end_column = (rect.x1 + 1)
                        .saturating_sub(tx * CELL_RESOLUTION)
                        .min(CELL_RESOLUTION + 1);
                    let end_row = (rect.z1 + 1)
                        .saturating_sub(tz * CELL_RESOLUTION)
                        .min(CELL_RESOLUTION + 1);
                    if end_column > column && end_row > row {
                        self.mark((tx, tz), column, row, end_column - column, end_row - row);
                    }
                }
            }
        }
    }

    /// Gives every tile taken back to the streamer and answers what changed, in tile order.
    pub(crate) fn finish(self) -> Changed {
        for (tile, data) in self.tiles {
            if let Some(data) = data {
                self.stream.put_edited(tile.0, tile.1, data);
            }
        }
        let mut changed: Changed = self.changed.into_iter().collect();
        changed.sort_by_key(|(tile, _)| (tile.1, tile.0));
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{StreamingSettings, TerrainLayer, TerrainManifest};

    /// A 2 × 2 terrain of flat tiles at height 0, 1024 metres across (2 m cells), 100 m tall,
    /// held as overrides so no file is read.
    fn flat_terrain() -> TerrainStreamer {
        let manifest = TerrainManifest::new(
            (2, 2),
            vec![TerrainLayer::new("ground"), TerrainLayer::new("road")],
        );
        let layout = TerrainLayout {
            tiles: (2, 2),
            world_size: 1024.0,
            height_scale: 100.0,
        };
        let mut stream = TerrainStreamer::new(
            std::path::Path::new("/nowhere/test.terrain.ron"),
            manifest,
            layout,
            StreamingSettings::default(),
        );
        for z in 0..2 {
            for x in 0..2 {
                stream.set_tile_override(x, z, std::sync::Arc::new(TileData::flat(0)));
            }
        }
        stream
    }

    fn height_at(stream: &mut TerrainStreamer, gx: u32, gz: u32) -> f32 {
        let mut grid = Grid::new(stream);
        let h = grid.height(gx, gz).unwrap();
        let layout = grid.layout;
        grid.finish();
        layout.height(h)
    }

    #[test]
    fn holes_are_cut_across_a_tile_edge_and_filled_again() {
        let mut stream = flat_terrain();
        // The terrain's centre is where its four tiles meet.
        let changed = set_holes(&mut stream, (0.0, 0.0), 5.0, true);
        assert_eq!(changed.len(), 4, "all four tiles");
        let cut = |stream: &mut TerrainStreamer| {
            let mut n = 0;
            for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let tile = stream.take_for_edit(x, z).expect("edited");
                n += tile.hole_bits().iter().map(|b| b.count_ones()).sum::<u32>();
                stream.put_edited(x, z, tile);
            }
            n
        };
        let holes = cut(&mut stream);
        // A circle 10 m across of 2 m cells.
        assert!((16..=24).contains(&holes), "{holes}");
        assert!(
            set_holes(&mut stream, (0.0, 0.0), 5.0, true).is_empty(),
            "already cut"
        );
        assert_eq!(set_holes(&mut stream, (0.0, 0.0), 8.0, false).len(), 4);
        assert_eq!(cut(&mut stream), 0);
        assert!(set_holes(&mut stream, (9000.0, 0.0), 5.0, true).is_empty());
    }

    #[test]
    fn a_raise_lifts_the_centre_and_both_tiles_on_a_shared_edge() {
        let mut stream = flat_terrain();
        // The centre of the terrain is the corner all four tiles share.
        let changed = sculpt(
            &mut stream,
            &Sculpt {
                tool: SculptTool::Raise,
                center: (0.0, 0.0),
                radius: 20.0,
                hardness: 0.5,
                amount: 5.0,
                target: 0.0,
                noise_size: 10.0,
                seed: 0,
                clear: Clearing::default(),
            },
        );
        assert_eq!(changed.len(), 4, "every tile holds the shared corner");
        assert!((height_at(&mut stream, 256, 256) - 5.0).abs() < 0.01);
        // The corner reads the same from each tile.
        for (tile, c, r) in [((0, 0), 256, 256), ((1, 1), 0, 0), ((1, 0), 0, 256)] {
            let mut grid = Grid::new(&mut stream);
            let h = grid.tile(tile).unwrap().height(c, r);
            grid.finish();
            assert_eq!(h, to_sample(5.0 * 655.35), "tile {tile:?}");
        }
        // Past the radius the ground is untouched.
        assert_eq!(height_at(&mut stream, 256 + 11, 256), 0.0);
    }

    #[test]
    fn a_path_levels_its_width_and_eases_back_over_its_falloff() {
        let mut stream = flat_terrain();
        let changed = flatten_path(
            &mut stream,
            &PathFlatten {
                points: vec![Vec3::new(-100.0, 10.0, 0.0), Vec3::new(100.0, 30.0, 0.0)],
                width: 8.0,
                falloff: 8.0,
                clear: Clearing::default(),
            },
        );
        assert!(!changed.is_empty());
        // Grid 256 is x = 0 (the middle of the path, 20 m up); 2 m cells.
        assert!((height_at(&mut stream, 256, 256) - 20.0).abs() < 0.01);
        assert!(
            (height_at(&mut stream, 256, 256 + 2) - 20.0).abs() < 0.01,
            "inside the width"
        );
        let shoulder = height_at(&mut stream, 256, 256 + 4);
        assert!(
            shoulder > 0.0 && shoulder < 20.0,
            "on the falloff: {shoulder}"
        );
        assert_eq!(
            height_at(&mut stream, 256, 256 + 9),
            0.0,
            "past the falloff"
        );
        // Along the path the height follows it.
        assert!((height_at(&mut stream, 256 - 50, 256) - 10.0).abs() < 0.01);
    }

    #[test]
    fn clearing_removes_trees_and_grass_on_the_path_only() {
        let mut stream = flat_terrain();
        {
            let mut tile = stream.take_for_edit(0, 0).unwrap();
            let tree = |column: f32| TreeInstance {
                column,
                row: 128.0,
                yaw: 0.0,
                scale: 1.0,
                layer: 0,
            };
            tile.set_trees(vec![tree(128.0), tree(10.0)]);
            tile.set_density(128, 128, 200);
            tile.set_density(10, 10, 200);
            stream.put_edited(0, 0, tile);
        }
        // Through the middle of tile (0, 0): x = -256, z from -300 to -200.
        flatten_path(
            &mut stream,
            &PathFlatten {
                points: vec![
                    Vec3::new(-256.0, 0.0, -300.0),
                    Vec3::new(-256.0, 0.0, -200.0),
                ],
                width: 6.0,
                falloff: 0.0,
                clear: Clearing {
                    trees: true,
                    grass: true,
                },
            },
        );
        let tile = stream.take_for_edit(0, 0).unwrap();
        assert_eq!(tile.trees().len(), 1);
        assert_eq!(tile.trees()[0].column, 10.0);
        assert_eq!(tile.density(128, 128), 0);
        assert_eq!(tile.density(10, 10), 200);
    }

    #[test]
    fn painting_lays_a_layer_on_and_keeps_weights_whole() {
        let weights = painted([255, 0, 0, 0, 0, 0, 0, 0], 2, 0.5);
        // Within rounding of whole.
        let sum: u32 = weights.iter().map(|&w| u32::from(w)).sum();
        assert!((254..=256).contains(&sum), "{weights:?}");
        assert!(weights[2] >= 127);
        assert_eq!(painted([255, 0, 0, 0, 0, 0, 0, 0], 2, 1.0)[2], 255);
    }

    #[test]
    fn falloff_is_whole_inside_the_hardness_and_none_at_the_edge() {
        assert_eq!(falloff(1.0, 10.0, 0.5), 1.0);
        assert_eq!(falloff(10.0, 10.0, 0.5), 0.0);
        let half = falloff(7.5, 10.0, 0.5);
        assert!((half - 0.5).abs() < 1e-5);
    }
}
