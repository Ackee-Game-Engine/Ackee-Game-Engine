//! Terrain: large heightmapped ground split into tiles.
//!
//! A terrain is a [`TerrainManifest`] (`*.terrain.ron`: the tile grid, splat layers and each
//! tile's content hash) plus one [`TileData`] file per tile: 257 × 257 16-bit heights, two
//! RGBA8 splat maps (up to eight layers), a hole mask and a foliage density map. A [`Terrain`]
//! component places one in the world, centered on its entity: `world_size` meters along X
//! (tiles are square), heights from 0 to `height_scale` meters above the entity. Only the
//! entity's translation applies; terrains are not rotated or scaled.
//!
//! [`TerrainQuery`] answers height, normal and layer questions at a point from whatever tiles
//! a [`TileSource`] has loaded. Each cell is split into two triangles along the diagonal from
//! its (−X, +Z) corner to its (+X, −Z) corner, the same split rapier's heightfields use, so
//! heights agree with physics.
//!
//! **Far out (Phase 55b).** A terrain thousands of kilometres across, or one the floating
//! origin has moved far from `(0, 0, 0)`, has corners and an entity translation too large for
//! `f32` to place a point to the centimetre. Past [`PRECISE_BEYOND`] metres the layout and the
//! queries work in `f64` and round once, at the end ([`TerrainLayout::tile_center_in`],
//! [`local_xz`], [`TerrainQuery::height_at_local`]); nearer, they keep the `f32` arithmetic
//! every terrain had, bit for bit.

pub mod asset;
pub mod biome;
pub mod edit;
pub mod foliage;
pub mod lod;
pub mod manifest;
pub mod material;
pub mod road;
pub mod stack;
pub mod streaming;
pub mod tile;
pub mod tunnel;

use std::fmt;
use std::path::PathBuf;

use ackee_core::math::Vec3;

pub use asset::{
    SaveReport, TerrainAsset, decode_stored_tile, decode_tile, load_stored_tile, load_tile,
};
pub use biome::{BiomeMap, biome_path};
pub use foliage::{FOLIAGE_SUFFIX, FoliageInstance, FoliageLayer, GrassLayer};
pub use manifest::{
    MANIFEST_SUFFIX, MANIFEST_VERSION, MAX_TILES, TILE_EXTENSION, TerrainLayer, TerrainManifest,
    TextureKind, tile_dir, tile_path,
};
pub use stack::{Delta, PaintedTile, StackBlend, StackLayer, StackSource};
pub use streaming::{
    StreamingRequest, StreamingSettings, StreamingUpdate, TILE_MEMORY, TerrainStream,
    TerrainStreamer,
};
pub use tile::{
    CELL_RESOLUTION, MAX_LAYERS, MAX_TREES, TILE_CELL_SIZES, TileData, TileRect, TreeInstance,
    VERTEX_RESOLUTION, decode_pages, encode_pages,
};

/// Metres from the world origin, or across a terrain, past which terrain placement works in
/// `f64` (Phase 55b). Within it the `f32` arithmetic is exact enough and unchanged.
pub const PRECISE_BEYOND: f32 = 4096.0;

/// A world point's `x` and `z` in a terrain's own space, the terrain's entity at `origin`:
/// subtracted in `f64` once either is past [`PRECISE_BEYOND`], so a point near the camera on
/// a terrain the floating origin has moved far keeps its millimetres; in `f32` otherwise, as
/// it always was.
pub fn local_xz(x: f32, z: f32, origin: Vec3) -> (f64, f64) {
    let far = origin.x.abs().max(origin.z.abs()).max(x.abs()).max(z.abs()) > PRECISE_BEYOND;
    if far {
        (
            f64::from(x) - f64::from(origin.x),
            f64::from(z) - f64::from(origin.z),
        )
    } else {
        (f64::from(x - origin.x), f64::from(z - origin.z))
    }
}

/// Places a terrain asset in the world, centered on the entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Terrain {
    /// The `*.terrain.ron` manifest.
    pub asset: PathBuf,
    /// Size along X in meters. Tiles are square, so the size along Z follows from the grid.
    pub world_size: f32,
    /// Height in meters of the highest sample (65535) above the entity.
    pub height_scale: f32,
    /// The collision layer of the terrain's height fields.
    pub layer: String,
    pub friction: f32,
    /// Friction per painted layer, in the manifest's layer order; a layer past the end of the
    /// list, and an empty list, means `friction`. A tile takes the friction of the layer with
    /// the most weight at its centre, which the weather then lowers by how wet the ground is.
    ///
    /// Deliberately **not** part of the terrain hash: the friction a tile is wearing changes
    /// every time it rains, and a handshake that compared it would fail on the weather.
    pub layer_friction: Vec<f32>,
    /// Around cameras, tiles within this many meters stream in.
    pub load_radius: f32,
    /// Tiles loaded at most.
    pub tile_budget: u32,
}

impl ackee_ecs::Component for Terrain {}

/// Terrain within this many meters of a camera or character gets colliders.
pub const DEFAULT_COLLIDER_RADIUS: f32 = 64.0;

/// Keeps terrain collidable around the entity: tiles within `collider_radius` meters
/// (horizontally) get height field colliders. Cameras and character controllers are sources
/// without this component (reaching [`DEFAULT_COLLIDER_RADIUS`]), and so are dynamic bodies,
/// for the tile under them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamingSource {
    pub collider_radius: f32,
}

impl Default for StreamingSource {
    fn default() -> Self {
        Self {
            collider_radius: DEFAULT_COLLIDER_RADIUS,
        }
    }
}

impl ackee_ecs::Component for StreamingSource {}

impl Terrain {
    /// The dry friction of a painted layer: [`Terrain::layer_friction`] where it says, and
    /// [`Terrain::friction`] where it does not.
    pub fn friction_of_layer(&self, layer: usize) -> f32 {
        self.layer_friction
            .get(layer)
            .copied()
            .filter(|f| f.is_finite() && *f >= 0.0)
            .unwrap_or(self.friction)
    }

    /// Where this terrain's tiles lie, given its manifest's grid.
    pub fn layout(&self, manifest: &TerrainManifest) -> TerrainLayout {
        TerrainLayout {
            tiles: manifest.tiles,
            world_size: self.world_size,
            height_scale: self.height_scale,
        }
    }
}

#[derive(Debug)]
pub enum TerrainError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    Invalid {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for TerrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "cannot read or write `{}`: {source}", path.display())
            }
            Self::Parse { path, message } => {
                write!(
                    f,
                    "invalid terrain manifest `{}`: {message}",
                    path.display()
                )
            }
            Self::Invalid { path, message } => {
                write!(f, "invalid terrain file `{}`: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for TerrainError {}

/// The placement of a terrain's tiles in its entity's space: the grid spans
/// `-extent / 2 ..= extent / 2` on X and Z, and heights run from 0 to `height_scale`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainLayout {
    /// Tiles along X and Z.
    pub tiles: (u32, u32),
    /// Size along X in meters.
    pub world_size: f32,
    pub height_scale: f32,
}

impl TerrainLayout {
    /// The side of one tile in meters.
    pub fn tile_size(&self) -> f32 {
        self.world_size / self.tiles.0 as f32
    }

    /// The side of one cell in meters.
    pub fn cell_size(&self) -> f32 {
        self.tile_size() / CELL_RESOLUTION as f32
    }

    /// The terrain's size along X and Z.
    pub fn extent(&self) -> [f32; 2] {
        [self.world_size, self.tile_size() * self.tiles.1 as f32]
    }

    /// Whether the terrain reaches past [`PRECISE_BEYOND`] from its centre, where its corners
    /// are worked out in `f64`.
    pub fn is_large(&self) -> bool {
        let [width, depth] = self.extent();
        width.max(depth) * 0.5 > PRECISE_BEYOND
    }

    /// The (−X, −Z) corner of tile `(x, z)`, in `f64`.
    pub fn tile_min_f64(&self, x: u32, z: u32) -> [f64; 2] {
        // The same sizes the queries locate points with.
        let [width, depth] = self.extent().map(f64::from);
        let size = f64::from(self.tile_size());
        [
            -width / 2.0 + f64::from(x) * size,
            -depth / 2.0 + f64::from(z) * size,
        ]
    }

    /// The centre of tile `(x, z)` in the world, the terrain's entity at `origin`: worked out
    /// in `f64` and rounded once for a large terrain or a far one (Phase 55b), and exactly as
    /// `origin + tile_center` otherwise.
    pub fn tile_center_in(&self, origin: Vec3, x: u32, z: u32) -> Vec3 {
        let far = origin.x.abs().max(origin.z.abs()) > PRECISE_BEYOND;
        if !far && !self.is_large() {
            let [cx, cz] = self.tile_center(x, z);
            return origin + Vec3::new(cx, 0.0, cz);
        }
        let [min_x, min_z] = self.tile_min_f64(x, z);
        let half = f64::from(self.tile_size()) / 2.0;
        Vec3::new(
            (f64::from(origin.x) + min_x + half) as f32,
            origin.y,
            (f64::from(origin.z) + min_z + half) as f32,
        )
    }

    /// The (−X, −Z) corner of tile `(x, z)` in the world, the terrain's entity at `origin`
    /// (`y` is the entity's): in `f64` for a far or a large terrain, as [`tile_center_in`]
    /// (Phase 55b), and exactly `origin + tile_min` otherwise.
    ///
    /// [`tile_center_in`]: Self::tile_center_in
    pub fn tile_corner_in(&self, origin: Vec3, x: u32, z: u32) -> Vec3 {
        let far = origin.x.abs().max(origin.z.abs()) > PRECISE_BEYOND;
        if !far && !self.is_large() {
            let [min_x, min_z] = self.tile_min(x, z);
            return Vec3::new(origin.x + min_x, origin.y, origin.z + min_z);
        }
        let [min_x, min_z] = self.tile_min_f64(x, z);
        Vec3::new(
            (f64::from(origin.x) + min_x) as f32,
            origin.y,
            (f64::from(origin.z) + min_z) as f32,
        )
    }

    /// The (−X, −Z) corner of tile `(x, z)`.
    pub fn tile_min(&self, x: u32, z: u32) -> [f32; 2] {
        if self.is_large() {
            let [a, b] = self.tile_min_f64(x, z);
            return [a as f32, b as f32];
        }
        let [width, depth] = self.extent();
        let size = self.tile_size();
        [
            -width / 2.0 + x as f32 * size,
            -depth / 2.0 + z as f32 * size,
        ]
    }

    /// The center of tile `(x, z)` on the ground plane.
    pub fn tile_center(&self, x: u32, z: u32) -> [f32; 2] {
        let [min_x, min_z] = self.tile_min(x, z);
        let half = self.tile_size() / 2.0;
        [min_x + half, min_z + half]
    }

    /// A height sample in meters.
    pub fn height(&self, sample: u16) -> f32 {
        (f64::from(sample) / f64::from(u16::MAX) * f64::from(self.height_scale)) as f32
    }

    /// The tile under a point, if the point is on the terrain. Points on a shared edge belong
    /// to the tile on the +X / +Z side, except along the terrain's far edges.
    pub fn tile_at(&self, x: f32, z: f32) -> Option<(u32, u32)> {
        self.locate(x, z).map(|l| l.tile)
    }

    fn locate(&self, x: f32, z: f32) -> Option<Location> {
        self.locate_f64(f64::from(x), f64::from(z))
    }

    fn locate_f64(&self, x: f64, z: f64) -> Option<Location> {
        let [width, depth] = self.extent();
        let cell = f64::from(self.tile_size()) / f64::from(CELL_RESOLUTION);
        let axis = |p: f64, extent: f32, tiles: u32| -> Option<(u32, u32, f64)> {
            let grid = (p + f64::from(extent) / 2.0) / cell;
            let cells = f64::from(tiles * CELL_RESOLUTION);
            if !(0.0..=cells).contains(&grid) {
                return None;
            }
            let tile = ((grid / f64::from(CELL_RESOLUTION)) as u32).min(tiles - 1);
            let local = grid - f64::from(tile * CELL_RESOLUTION);
            let column = (local as u32).min(CELL_RESOLUTION - 1);
            Some((tile, column, local - f64::from(column)))
        };
        let (tx, column, u) = axis(x, width, self.tiles.0)?;
        let (tz, row, v) = axis(z, depth, self.tiles.1)?;
        Some(Location {
            tile: (tx, tz),
            cell: (column, row),
            u,
            v,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct Location {
    tile: (u32, u32),
    cell: (u32, u32),
    /// Position inside the cell along X and Z, 0 to 1.
    u: f64,
    v: f64,
}

/// Tiles a query can read: a whole [`TerrainAsset`], or the tiles a streamer has loaded.
pub trait TileSource {
    /// Tiles along X and Z.
    fn tiles(&self) -> (u32, u32);
    /// Tile `(x, z)`, if it is loaded.
    fn tile(&self, x: u32, z: u32) -> Option<&TileData>;
}

/// Height, normal and layer queries on a terrain, in its entity's space (see [`TerrainLayout`]).
/// Every query answers `None` off the terrain, over a hole, or where the tile is not loaded.
#[derive(Debug, Clone, Copy)]
pub struct TerrainQuery<'a, S: ?Sized> {
    pub layout: TerrainLayout,
    pub source: &'a S,
}

impl<'a, S: TileSource + ?Sized> TerrainQuery<'a, S> {
    pub fn new(layout: TerrainLayout, source: &'a S) -> Self {
        debug_assert_eq!(layout.tiles, source.tiles(), "the layout and tiles differ");
        Self { layout, source }
    }

    /// The four corner heights of the cell under a point, in meters: `[h00, h10, h01, h11]`
    /// where `h10` is the +Z corner and `h01` the +X corner.
    fn cell(&self, x: f32, z: f32) -> Option<(Location, &'a TileData, [f64; 4])> {
        self.cell_f64(f64::from(x), f64::from(z))
    }

    fn cell_f64(&self, x: f64, z: f64) -> Option<(Location, &'a TileData, [f64; 4])> {
        let location = self.layout.locate_f64(x, z)?;
        let tile = self.source.tile(location.tile.0, location.tile.1)?;
        let (c, r) = location.cell;
        if tile.is_hole(c, r) {
            return None;
        }
        let scale = f64::from(self.layout.height_scale) / f64::from(u16::MAX);
        let h = |c, r| f64::from(tile.height(c, r)) * scale;
        Some((
            location,
            tile,
            [h(c, r), h(c, r + 1), h(c + 1, r), h(c + 1, r + 1)],
        ))
    }

    /// Whether a point (in the terrain's space) is over a hole in it. False off the terrain and
    /// where the tile is not loaded.
    pub fn is_hole_at_local(&self, x: f64, z: f64) -> bool {
        self.layout.locate_f64(x, z).is_some_and(|location| {
            self.source
                .tile(location.tile.0, location.tile.1)
                .is_some_and(|tile| tile.is_hole(location.cell.0, location.cell.1))
        })
    }

    /// The ground height under a point.
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let (Location { u, v, .. }, _, [h00, h10, h01, h11]) = self.cell(x, z)?;
        let height = if u + v <= 1.0 {
            h00 + u * (h01 - h00) + v * (h10 - h00)
        } else {
            h11 + (1.0 - u) * (h10 - h11) + (1.0 - v) * (h01 - h11)
        };
        Some(height as f32)
    }

    /// [`TerrainQuery::height_at`] at a point given in `f64` (see [`local_xz`]): what a far
    /// terrain is asked with (Phase 55b).
    pub fn height_at_local(&self, x: f64, z: f64) -> Option<f32> {
        let (Location { u, v, .. }, _, [h00, h10, h01, h11]) = self.cell_f64(x, z)?;
        let height = if u + v <= 1.0 {
            h00 + u * (h01 - h00) + v * (h10 - h00)
        } else {
            h11 + (1.0 - u) * (h10 - h11) + (1.0 - v) * (h01 - h11)
        };
        Some(height as f32)
    }

    /// [`TerrainQuery::height_and_normal_at`] at a point given in `f64` (see [`local_xz`]).
    pub fn height_and_normal_at_local(&self, x: f64, z: f64) -> Option<(f32, Vec3)> {
        let (Location { u, v, .. }, _, [h00, h10, h01, h11]) = self.cell_f64(x, z)?;
        let lower = u + v <= 1.0;
        let height = if lower {
            h00 + u * (h01 - h00) + v * (h10 - h00)
        } else {
            h11 + (1.0 - u) * (h10 - h11) + (1.0 - v) * (h01 - h11)
        };
        let (dx, dz) = if lower {
            (h01 - h00, h10 - h00)
        } else {
            (h11 - h10, h11 - h01)
        };
        let cell = f64::from(self.layout.cell_size());
        let normal = Vec3::new((-dx / cell) as f32, 1.0, (-dz / cell) as f32);
        Some((height as f32, normal.normalize()))
    }

    /// The upward unit normal of the ground triangle under a point.
    pub fn normal_at(&self, x: f32, z: f32) -> Option<Vec3> {
        let (Location { u, v, .. }, _, [h00, h10, h01, h11]) = self.cell(x, z)?;
        let (dx, dz) = if u + v <= 1.0 {
            (h01 - h00, h10 - h00)
        } else {
            (h11 - h10, h11 - h01)
        };
        let cell = f64::from(self.layout.cell_size());
        let normal = Vec3::new((-dx / cell) as f32, 1.0, (-dz / cell) as f32);
        Some(normal.normalize())
    }

    /// [`TerrainQuery::height_at`] and [`TerrainQuery::normal_at`] at once, from one lookup of
    /// the cell: each is exactly what the call of its own would answer, for half the lookups.
    pub fn height_and_normal_at(&self, x: f32, z: f32) -> Option<(f32, Vec3)> {
        let (Location { u, v, .. }, _, [h00, h10, h01, h11]) = self.cell(x, z)?;
        let lower = u + v <= 1.0;
        let height = if lower {
            h00 + u * (h01 - h00) + v * (h10 - h00)
        } else {
            h11 + (1.0 - u) * (h10 - h11) + (1.0 - v) * (h01 - h11)
        };
        let (dx, dz) = if lower {
            (h01 - h00, h10 - h00)
        } else {
            (h11 - h10, h11 - h01)
        };
        let cell = f64::from(self.layout.cell_size());
        let normal = Vec3::new((-dx / cell) as f32, 1.0, (-dz / cell) as f32);
        Some((height as f32, normal.normalize()))
    }

    /// The layer weights under a point, blended from the cell's corners and scaled to add up
    /// to 1. Unpainted ground is the first layer.
    pub fn layer_weights_at(&self, x: f32, z: f32) -> Option<[f32; MAX_LAYERS]> {
        let (
            Location {
                cell: (c, r), u, v, ..
            },
            tile,
            _,
        ) = self.cell(x, z)?;
        let corners = [
            (tile.splat(c, r), (1.0 - u) * (1.0 - v)),
            (tile.splat(c + 1, r), u * (1.0 - v)),
            (tile.splat(c, r + 1), (1.0 - u) * v),
            (tile.splat(c + 1, r + 1), u * v),
        ];
        let mut weights = [0.0f64; MAX_LAYERS];
        for (splat, share) in corners {
            for (w, s) in weights.iter_mut().zip(splat) {
                *w += f64::from(s) * share;
            }
        }
        let total: f64 = weights.iter().sum();
        if total <= 0.0 {
            let mut first = [0.0; MAX_LAYERS];
            first[0] = 1.0;
            return Some(first);
        }
        Some(weights.map(|w| (w / total) as f32))
    }

    /// The layer with the most weight under a point (the first of equals).
    pub fn layer_at(&self, x: f32, z: f32) -> Option<usize> {
        let weights = self.layer_weights_at(x, z)?;
        let mut best = 0;
        for (i, &w) in weights.iter().enumerate() {
            if w > weights[best] {
                best = i;
            }
        }
        Some(best)
    }
}
