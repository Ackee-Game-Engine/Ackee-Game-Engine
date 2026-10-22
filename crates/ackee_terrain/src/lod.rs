//! Level of detail: which quadtree nodes of which tiles to draw (CDLOD).
//!
//! Every tile is a quadtree of [`LEVELS`] levels. A node at level `L` covers
//! `GRID << L` cells and is drawn with the same `GRID` × `GRID` mesh, so its vertices sit on
//! every `2^L`-th height sample: level 0 draws every sample, level 3 the whole tile with one
//! vertex per 8 samples.
//!
//! [`LodRanges`] gives each level the distance it reaches to. [`select`] walks each tile from
//! its root: a node splits into its children while the camera is within the next finer level's
//! range, and children entirely outside that range are drawn with their parent's detail. Near
//! the end of its range a node's vertices morph toward the next coarser grid (the vertex
//! shader moves every odd vertex onto its even neighbour), so by the boundary where a coarser
//! node takes over, the finer node's edge matches it exactly: no cracks, and no popping.
//!
//! Ranges double from level to level, and the finest reaches a `detail` number of leaf nodes
//! away (at least two), so neighbouring nodes differ by at most one level.

use ackee_core::math::Vec3;

use crate::TerrainLayout;
use crate::tile::{CELL_RESOLUTION, TileData};

/// Cells along each side of a level-0 node, and quads along each side of the node mesh.
pub const GRID: u32 = 32;
/// Quadtree levels per tile: nodes of 32, 64, 128 and 256 cells.
pub const LEVELS: usize = 4;
/// The level of a tile's root node.
pub const ROOT_LEVEL: u32 = LEVELS as u32 - 1;
/// Where in a level's range its vertices start to morph (as a share of the range beyond the
/// finer level's).
pub const MORPH_START: f32 = 0.7;
/// Vertices finish morphing a little before the range ends, so rounding can't leave a finer
/// node unmorphed where a coarser one begins.
pub const MORPH_END: f32 = 0.98;

/// The lowest and highest height sample under every node of a tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileBounds {
    /// Per level, `(min, max)` for each node row by row (`8 × 8` nodes at level 0).
    levels: [Vec<(u16, u16)>; LEVELS],
}

impl TileBounds {
    pub fn new(tile: &TileData) -> Self {
        let nodes = CELL_RESOLUTION / GRID;
        let mut level0 = Vec::with_capacity((nodes * nodes) as usize);
        for nz in 0..nodes {
            for nx in 0..nodes {
                let mut range = (u16::MAX, u16::MIN);
                for row in nz * GRID..=(nz + 1) * GRID {
                    for column in nx * GRID..=(nx + 1) * GRID {
                        let h = tile.height(column, row);
                        range = (range.0.min(h), range.1.max(h));
                    }
                }
                level0.push(range);
            }
        }
        let mut levels: [Vec<(u16, u16)>; LEVELS] = Default::default();
        levels[0] = level0;
        for level in 1..LEVELS {
            let side = nodes >> level;
            let finer = &levels[level - 1];
            let finer_side = side * 2;
            let merged = (0..side * side)
                .map(|i| {
                    let (x, z) = (i % side, i / side);
                    [(0, 0), (1, 0), (0, 1), (1, 1)]
                        .iter()
                        .map(|(dx, dz)| finer[((z * 2 + dz) * finer_side + x * 2 + dx) as usize])
                        .fold((u16::MAX, u16::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)))
                })
                .collect();
            levels[level] = merged;
        }
        Self { levels }
    }

    /// The height range of the node at `level` whose first cell is `(column, row)`.
    pub fn node(&self, level: u32, column: u32, row: u32) -> (u16, u16) {
        let size = GRID << level;
        let side = CELL_RESOLUTION / size;
        self.levels[level as usize][((row / size) * side + column / size) as usize]
    }
}

/// How far each level reaches, in meters from the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodRanges {
    /// Per level; the root level reaches everywhere.
    pub ranges: [f32; LEVELS],
}

impl LodRanges {
    /// Ranges for a terrain whose level-0 nodes are `leaf_size` meters across: level 0 reaches
    /// `detail` leaf nodes, and each coarser level twice as far. `detail` below 2 is raised to
    /// 2, which keeps neighbours within one level of each other.
    pub fn new(leaf_size: f32, detail: f32) -> Self {
        let base = leaf_size * detail.max(2.0);
        let mut ranges = [f32::INFINITY; LEVELS];
        for (level, range) in ranges.iter_mut().enumerate().take(LEVELS - 1) {
            *range = base * (1 << level) as f32;
        }
        Self { ranges }
    }

    /// The same ranges for a terrain layout, from its cell size.
    pub fn for_layout(layout: &TerrainLayout, detail: f32) -> Self {
        Self::new(layout.cell_size() * GRID as f32, detail)
    }

    /// Every range multiplied (shadow maps use coarser detail).
    pub fn scaled(&self, factor: f32) -> Self {
        Self {
            ranges: self.ranges.map(|r| r * factor),
        }
    }

    /// Where a level's vertices start and finish morphing toward the next coarser level.
    pub fn morph(&self, level: u32) -> (f32, f32) {
        let level = level as usize;
        let end = self.ranges[level];
        if end.is_infinite() {
            // Never morphs (and never divides by zero in the shader).
            return (f32::MAX * 0.5, f32::MAX);
        }
        let previous = if level == 0 {
            0.0
        } else {
            self.ranges[level - 1]
        };
        let end = end * MORPH_END;
        (previous + (end - previous) * MORPH_START, end)
    }
}

/// A node to draw: `GRID` × `GRID` quads covering `GRID << level` cells of a tile from cell
/// `(column, row)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SelectedNode {
    pub tile: (u32, u32),
    pub cell: (u32, u32),
    pub level: u32,
}

impl SelectedNode {
    /// The node's corners in the terrain entity's space, with the heights in `bounds`.
    pub fn bounds(&self, layout: &TerrainLayout, bounds: &TileBounds) -> (Vec3, Vec3) {
        node_box(layout, self.tile, self.cell, self.level, bounds)
    }
}

/// Where tiles are and what they hold, for [`select`].
pub trait LodSource {
    /// The bounds of tile `(x, z)`, if it is loaded.
    fn bounds(&self, x: u32, z: u32) -> Option<&TileBounds>;

    /// The loaded tiles, when the source can list them: selection then visits those rather
    /// than every tile of the grid, which for a sparse terrain of 4096 × 4096 tiles (Phase
    /// 55b) is the difference between a few dozen lookups and sixteen million.
    fn loaded(&self) -> Option<Vec<(u32, u32)>> {
        None
    }
}

/// Selects the nodes to draw from `camera` (in the terrain entity's space). `visible` is asked
/// about each node's box (minimum and maximum corner, in the entity's space) and culls the
/// nodes it refuses. Nodes are appended to `out` tile by tile.
pub fn select(
    layout: &TerrainLayout,
    source: &dyn LodSource,
    camera: Vec3,
    ranges: &LodRanges,
    visible: &mut dyn FnMut(Vec3, Vec3) -> bool,
    out: &mut Vec<SelectedNode>,
) {
    let (width, depth) = layout.tiles;
    // Row by row either way, so the nodes come out in the same order.
    let tiles: Vec<(u32, u32)> = match source.loaded() {
        Some(mut loaded) => {
            loaded.sort_unstable_by_key(|&(x, z)| (z, x));
            loaded
        }
        None => (0..depth)
            .flat_map(|z| (0..width).map(move |x| (x, z)))
            .collect(),
    };
    for (x, z) in tiles {
        let Some(bounds) = source.bounds(x, z) else {
            continue;
        };
        let mut walk = Walk {
            layout,
            bounds,
            tile: (x, z),
            camera,
            ranges,
            visible: &mut *visible,
            out: &mut *out,
        };
        walk.node((0, 0), ROOT_LEVEL);
    }
}

struct Walk<'a> {
    layout: &'a TerrainLayout,
    bounds: &'a TileBounds,
    tile: (u32, u32),
    camera: Vec3,
    ranges: &'a LodRanges,
    visible: &'a mut dyn FnMut(Vec3, Vec3) -> bool,
    out: &'a mut Vec<SelectedNode>,
}

impl Walk<'_> {
    /// Handles a node: returns false when the node is beyond its level's range, so its parent
    /// must draw the area instead.
    fn node(&mut self, cell: (u32, u32), level: u32) -> bool {
        let (min, max) = node_box(self.layout, self.tile, cell, level, self.bounds);
        if !within(min, max, self.camera, self.ranges.ranges[level as usize]) {
            return false;
        }
        if !(self.visible)(min, max) {
            return true;
        }
        if level == 0
            || !within(
                min,
                max,
                self.camera,
                self.ranges.ranges[level as usize - 1],
            )
        {
            self.push(cell, level);
            return true;
        }
        let half = GRID << (level - 1);
        for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let child = (cell.0 + dx * half, cell.1 + dz * half);
            if !self.node(child, level - 1) {
                // Beyond the finer level's reach: drawn at the finer node's size, but every
                // vertex is past its morph range, so it matches this level's grid.
                let (min, max) = node_box(self.layout, self.tile, child, level - 1, self.bounds);
                if (self.visible)(min, max) {
                    self.push(child, level - 1);
                }
            }
        }
        true
    }

    fn push(&mut self, cell: (u32, u32), level: u32) {
        self.out.push(SelectedNode {
            tile: self.tile,
            cell,
            level,
        });
    }
}

fn node_box(
    layout: &TerrainLayout,
    tile: (u32, u32),
    cell: (u32, u32),
    level: u32,
    bounds: &TileBounds,
) -> (Vec3, Vec3) {
    let [min_x, min_z] = layout.tile_min(tile.0, tile.1);
    let cell_size = layout.cell_size();
    let size = (GRID << level) as f32 * cell_size;
    let (low, high) = bounds.node(level, cell.0, cell.1);
    let x = min_x + cell.0 as f32 * cell_size;
    let z = min_z + cell.1 as f32 * cell_size;
    (
        Vec3::new(x, layout.height(low), z),
        Vec3::new(x + size, layout.height(high), z + size),
    )
}

/// Whether a box comes within `range` of a point.
fn within(min: Vec3, max: Vec3, point: Vec3, range: f32) -> bool {
    range.is_infinite() || point.clamp(min, max).distance_squared(point) <= range * range
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TerrainAsset, TerrainLayer, TileSource};

    struct All<'a>(&'a TerrainAsset, Vec<TileBounds>);

    impl LodSource for All<'_> {
        fn bounds(&self, x: u32, z: u32) -> Option<&TileBounds> {
            let (width, _) = self.0.tiles();
            self.1.get((z * width + x) as usize)
        }
    }

    fn terrain(tiles: (u32, u32)) -> All<'static> {
        let asset = Box::leak(Box::new(TerrainAsset::from_heights(
            tiles,
            vec![TerrainLayer::new("ground")],
            |x, z| ((x * 37 + z * 11) % 1000) as u16,
        )));
        let bounds = asset
            .manifest
            .tile_coords()
            .map(|(x, z)| TileBounds::new(asset.tile(x, z)))
            .collect();
        All(asset, bounds)
    }

    #[test]
    fn bounds_cover_their_nodes() {
        let mut tile = TileData::flat(100);
        tile.set_height(40, 100, 7);
        tile.set_height(64, 64, 900);
        let bounds = TileBounds::new(&tile);
        assert_eq!(bounds.node(0, 32, 96), (7, 100));
        // A shared corner belongs to all four nodes around it.
        assert_eq!(bounds.node(0, 32, 32), (100, 900));
        assert_eq!(bounds.node(0, 64, 64), (100, 900));
        assert_eq!(bounds.node(0, 0, 0), (100, 100));
        assert_eq!(bounds.node(1, 0, 64), (7, 900));
        assert_eq!(bounds.node(3, 0, 0), (7, 900));
        assert_eq!(bounds.node(2, 128, 128), (100, 100));
    }

    #[test]
    fn ranges_double_and_morph_before_they_end() {
        let ranges = LodRanges::new(32.0, 3.0);
        assert_eq!(ranges.ranges, [96.0, 192.0, 384.0, f32::INFINITY]);
        let (start, end) = ranges.morph(1);
        assert!((end - 192.0 * MORPH_END).abs() < 1e-3);
        assert!((start - (96.0 + (end - 96.0) * MORPH_START)).abs() < 1e-3);
        assert_eq!(ranges.morph(3), (f32::MAX * 0.5, f32::MAX));
        assert_eq!(LodRanges::new(32.0, 0.5).ranges[0], 64.0);
    }

    /// Every cell of every tile is covered by exactly one selected node, wherever the camera
    /// is, and neighbouring nodes differ by at most one level.
    #[test]
    fn selections_cover_every_cell_once_and_neighbours_differ_by_one_level() {
        let source = terrain((3, 2));
        let layout = TerrainLayout {
            tiles: (3, 2),
            world_size: 768.0,
            height_scale: 100.0,
        };
        let ranges = LodRanges::for_layout(&layout, 2.0);
        let cameras = [
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(-384.0, 30.0, -256.0),
            Vec3::new(130.0, 5.0, 77.0),
            Vec3::new(1000.0, 400.0, 1000.0),
            Vec3::new(-250.0, 0.5, 200.0),
        ];
        for camera in cameras {
            let mut nodes = Vec::new();
            select(
                &layout,
                &source,
                camera,
                &ranges,
                &mut |_, _| true,
                &mut nodes,
            );
            let cells = (3 * CELL_RESOLUTION) as usize * (2 * CELL_RESOLUTION) as usize;
            let width = 3 * CELL_RESOLUTION;
            let mut level_of = vec![u32::MAX; cells];
            for node in &nodes {
                let size = GRID << node.level;
                for row in 0..size {
                    for column in 0..size {
                        let x = node.tile.0 * CELL_RESOLUTION + node.cell.0 + column;
                        let z = node.tile.1 * CELL_RESOLUTION + node.cell.1 + row;
                        let slot = &mut level_of[(z * width + x) as usize];
                        assert_eq!(*slot, u32::MAX, "cell ({x}, {z}) drawn twice from {camera}");
                        *slot = node.level;
                    }
                }
            }
            assert!(level_of.iter().all(|&l| l != u32::MAX), "a cell is missing");
            for z in 0..2 * CELL_RESOLUTION {
                for x in 0..width {
                    let here = level_of[(z * width + x) as usize];
                    if x + 1 < width {
                        let there = level_of[(z * width + x + 1) as usize];
                        assert!(here.abs_diff(there) <= 1, "levels {here} and {there} meet");
                    }
                    if z + 1 < 2 * CELL_RESOLUTION {
                        let there = level_of[((z + 1) * width + x) as usize];
                        assert!(here.abs_diff(there) <= 1, "levels {here} and {there} meet");
                    }
                }
            }
            // Near the camera, detail is finest.
            if camera.y < 10.0 {
                let x = ((camera.x + 384.0) / layout.cell_size()) as u32;
                let z = ((camera.z + 256.0) / layout.cell_size()) as u32;
                assert_eq!(level_of[(z * width + x) as usize], 0, "from {camera}");
            }
        }
    }

    /// Where a finer node meets a coarser one, the finer node's shared edge is beyond its
    /// morph end: its vertices have collapsed onto the coarser grid.
    #[test]
    fn edges_toward_coarser_nodes_are_fully_morphed() {
        let source = terrain((2, 2));
        let layout = TerrainLayout {
            tiles: (2, 2),
            world_size: 512.0,
            height_scale: 100.0,
        };
        let ranges = LodRanges::for_layout(&layout, 2.0);
        let mut rng = 12345u32;
        for _ in 0..40 {
            let mut next = || {
                rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (rng >> 8) as f32 / (1 << 24) as f32
            };
            let camera = Vec3::new(
                next() * 700.0 - 350.0,
                next() * 60.0,
                next() * 700.0 - 350.0,
            );
            let mut nodes = Vec::new();
            select(
                &layout,
                &source,
                camera,
                &ranges,
                &mut |_, _| true,
                &mut nodes,
            );
            for fine in &nodes {
                for coarse in nodes.iter().filter(|n| n.level == fine.level + 1) {
                    let (fmin, fmax) = fine.bounds(&layout, &source.1[0]);
                    let (cmin, cmax) = coarse.bounds(&layout, &source.1[0]);
                    let touches = fmin.x <= cmax.x
                        && cmin.x <= fmax.x
                        && fmin.z <= cmax.z
                        && cmin.z <= fmax.z;
                    if !touches {
                        continue;
                    }
                    // The shared edge is part of the coarser node's box, with its real heights.
                    let bounds = source.bounds(coarse.tile.0, coarse.tile.1).unwrap();
                    let (min, max) = coarse.bounds(&layout, bounds);
                    let shared_min = fmin.max(cmin).with_y(min.y);
                    let shared_max = fmax.min(cmax).with_y(max.y);
                    let distance = camera.clamp(shared_min, shared_max).distance(camera);
                    let (_, end) = ranges.morph(fine.level);
                    assert!(
                        distance >= end,
                        "a level {} node meets a level {} node {distance} m away, morphing until {end} m",
                        fine.level,
                        coarse.level
                    );
                }
            }
        }
    }

    #[test]
    fn culling_and_missing_tiles_skip_nodes() {
        struct Missing<'a>(&'a All<'static>);
        impl LodSource for Missing<'_> {
            fn bounds(&self, x: u32, z: u32) -> Option<&TileBounds> {
                (x != 1).then(|| self.0.bounds(x, z)).flatten()
            }
        }
        let source = terrain((2, 1));
        let layout = TerrainLayout {
            tiles: (2, 1),
            world_size: 512.0,
            height_scale: 10.0,
        };
        let ranges = LodRanges::for_layout(&layout, 2.0);
        let mut nodes = Vec::new();
        select(
            &layout,
            &Missing(&source),
            Vec3::ZERO,
            &ranges,
            &mut |_, _| true,
            &mut nodes,
        );
        assert!(!nodes.is_empty() && nodes.iter().all(|n| n.tile == (0, 0)));
        nodes.clear();
        // Only nodes whose box reaches past x = -100 are visible.
        select(
            &layout,
            &source,
            Vec3::new(0.0, 5.0, 0.0),
            &ranges,
            &mut |min, _| min.x < -100.0,
            &mut nodes,
        );
        assert!(!nodes.is_empty());
        for node in &nodes {
            let bounds = source.bounds(node.tile.0, node.tile.1).unwrap();
            assert!(node.bounds(&layout, bounds).0.x < -100.0);
        }
    }
}
