//! Terrain editing: sculpting, painting layers, holes, grass and trees with brushes, importing
//! and exporting heightmaps, and creating terrains.
//!
//! - A terrain being edited is a [`TerrainDocument`]: its manifest and the tiles the editor has
//!   loaded, changed in memory. Saving the scene writes the tiles that changed (and the
//!   manifest's hashes); opening another scene discards unsaved terrain edits with it.
//! - A brush stroke is a run of dabs ([`Editor::terrain_dab`]) with one [`BrushTool`]. Dabs work
//!   on the whole terrain's vertex grid, so edges shared by tiles change in both. Each dab
//!   re-uploads only the rectangle it changed to the GPU.
//! - When the stroke ends (the pointer is released, or [`Editor::finish_terrain_stroke`]), it
//!   becomes one undo step: an [`Edit::TerrainPatch`] per tile it touched, with the tile's
//!   changed rectangle before and after, compressed with zstd. Streamed worlds (the scene view
//!   and play mode) then load edited tiles from memory.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::scene::format::{EntityDesc, TerrainDesc};
use ackee_engine::terrain::{
    CELL_RESOLUTION, MAX_LAYERS, MAX_TILES, MAX_TREES, Terrain, TerrainAsset, TerrainLayer,
    TerrainLayout, TerrainManifest, TerrainQuery, TerrainStream, TileData, TileRect, TileSource,
    TreeInstance, load_tile, tile_path,
};

use crate::Editor;
use crate::gizmos::{GizmoLine, GizmoShape};
use crate::history::Edit;
use crate::picking::Ray;

/// How far raise, lower and noise move the ground per dab at full strength and amount.
pub const RAISE_METERS: f32 = 1.0;
/// Segments of a brush outline.
const OUTLINE_SEGMENTS: usize = 48;
/// How far above the ground the brush outline floats.
const OUTLINE_LIFT: f32 = 0.1;

/// What a brush does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrushTool {
    Raise,
    Lower,
    /// Moves heights toward their neighbours' average.
    Smooth,
    /// Moves heights toward the ground height where the stroke started.
    Flatten,
    /// Adds smooth value noise.
    Noise,
    /// A straight slope from where the stroke started to the brush, `radius` wide.
    Ramp,
    /// Adds weight to a splat layer (by index in the manifest).
    Paint {
        layer: usize,
    },
    /// Cuts holes in cells.
    Hole,
    /// Fills holes again.
    FillHole,
    /// Raises the grass density of cells.
    Grass,
    EraseGrass,
    /// Places trees of a tree layer (by index in the manifest's `trees`), `spacing` apart.
    Trees {
        layer: u8,
    },
    EraseTrees,
}

impl BrushTool {
    /// The undo label of a stroke.
    pub fn label(self) -> &'static str {
        match self {
            Self::Raise => "Raise terrain",
            Self::Lower => "Lower terrain",
            Self::Smooth => "Smooth terrain",
            Self::Flatten => "Flatten terrain",
            Self::Noise => "Add terrain noise",
            Self::Ramp => "Ramp terrain",
            Self::Paint { .. } => "Paint terrain layer",
            Self::Hole => "Cut terrain holes",
            Self::FillHole => "Fill terrain holes",
            Self::Grass => "Paint grass",
            Self::EraseGrass => "Erase grass",
            Self::Trees { .. } => "Paint trees",
            Self::EraseTrees => "Erase trees",
        }
    }
}

/// A terrain brush.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Brush {
    pub tool: BrushTool,
    /// Meters from the center to the edge.
    pub radius: f32,
    /// 0 to 1: how much a dab changes at the center.
    pub strength: f32,
    /// 0 to 1: the share of the radius at full strength; beyond it the effect falls off
    /// smoothly to the edge.
    pub hardness: f32,
    /// Trees: meters between trees.
    pub spacing: f32,
    /// Noise: meters across a noise feature.
    pub noise_size: f32,
    /// Noise and trees: the random pattern.
    pub seed: u64,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            tool: BrushTool::Raise,
            radius: 8.0,
            strength: 0.5,
            hardness: 0.3,
            spacing: 6.0,
            noise_size: 12.0,
            seed: 0,
        }
    }
}

impl Brush {
    /// How much the brush works at `distance` meters from its center: 1 within the hard part,
    /// falling smoothly to 0 at the radius.
    pub fn weight(&self, distance: f32) -> f32 {
        let radius = self.radius.max(1e-3);
        let r = distance / radius;
        if r >= 1.0 {
            return 0.0;
        }
        let inner = self.hardness.clamp(0.0, 1.0);
        if r <= inner {
            return 1.0;
        }
        let t = (1.0 - r) / (1.0 - inner);
        t * t * (3.0 - 2.0 * t)
    }
}

// ----- Patches -------------------------------------------------------------------------------

/// A rectangle of one tile's data, compressed (zstd): heights and splat weights of its
/// vertices, holes and density of its cells, and optionally the tile's trees.
#[derive(Clone, PartialEq, Eq)]
pub struct TerrainPatchData {
    bytes: Vec<u8>,
}

impl std::fmt::Debug for TerrainPatchData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TerrainPatchData({} bytes)", self.bytes.len())
    }
}

fn rect_points(rect: TileRect) -> impl Iterator<Item = (u32, u32)> {
    (rect.row..rect.row + rect.height)
        .flat_map(move |row| (rect.column..rect.column + rect.width).map(move |c| (c, row)))
}

impl TerrainPatchData {
    /// Captures `rect` of a tile, with its trees when `trees` is set.
    pub fn capture(tile: &TileData, rect: TileRect, trees: bool) -> Self {
        let mut raw = Vec::new();
        for (c, r) in rect_points(rect) {
            raw.extend_from_slice(&tile.height(c, r).to_le_bytes());
        }
        for (c, r) in rect_points(rect) {
            raw.extend_from_slice(&tile.splat(c, r));
        }
        for (c, r) in rect_points(rect.cells()) {
            raw.push(u8::from(tile.is_hole(c, r)));
            raw.push(tile.density(c, r));
        }
        raw.push(u8::from(trees));
        if trees {
            raw.extend_from_slice(&(tile.trees().len() as u32).to_le_bytes());
            for tree in tile.trees() {
                for value in [tree.column, tree.row, tree.yaw, tree.scale] {
                    raw.extend_from_slice(&value.to_le_bytes());
                }
                raw.push(tree.layer);
            }
        }
        Self {
            bytes: zstd::encode_all(&raw[..], 3).expect("compressing into memory"),
        }
    }

    /// Writes the captured data back into `rect` of a tile.
    pub fn restore(&self, tile: &mut TileData, rect: TileRect) -> Result<(), String> {
        let raw = zstd::decode_all(&self.bytes[..])
            .map_err(|e| format!("a terrain patch is damaged: {e}"))?;
        let vertices = (rect.width * rect.height) as usize;
        let cells = rect.cells();
        let cell_count = (cells.width * cells.height) as usize;
        let fixed = vertices * (2 + MAX_LAYERS) + cell_count * 2 + 1;
        if raw.len() < fixed {
            return Err("a terrain patch doesn't match its rectangle".into());
        }
        let (heights, rest) = raw.split_at(vertices * 2);
        let (splat, rest) = rest.split_at(vertices * MAX_LAYERS);
        let (cell_bytes, rest) = rest.split_at(cell_count * 2);
        for ((c, r), bytes) in rect_points(rect).zip(heights.as_chunks::<2>().0) {
            tile.set_height(c, r, u16::from_le_bytes(*bytes));
        }
        for ((c, r), weights) in rect_points(rect).zip(splat.as_chunks::<MAX_LAYERS>().0) {
            tile.set_splat(c, r, *weights);
        }
        for ((c, r), pair) in rect_points(cells).zip(cell_bytes.as_chunks::<2>().0) {
            tile.set_hole(c, r, pair[0] != 0);
            tile.set_density(c, r, pair[1]);
        }
        let (&has_trees, rest) = rest.split_first().expect("the length was checked");
        if has_trees != 0 {
            let count = rest
                .get(..4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
                .ok_or("a terrain patch's trees are truncated")?;
            let records = &rest[4..];
            if records.len() != count * 17 || count > MAX_TREES {
                return Err("a terrain patch's trees are truncated".into());
            }
            let trees = records
                .as_chunks::<17>()
                .0
                .iter()
                .map(|record| {
                    let float =
                        |at: usize| f32::from_le_bytes(record[at..at + 4].try_into().unwrap());
                    TreeInstance {
                        column: float(0),
                        row: float(4),
                        yaw: float(8),
                        scale: float(12),
                        layer: record[16],
                    }
                })
                .collect();
            tile.set_trees(trees);
        }
        Ok(())
    }

    /// The compressed size in bytes.
    pub fn compressed_len(&self) -> usize {
        self.bytes.len()
    }
}

// ----- Documents -----------------------------------------------------------------------------

/// A terrain being edited: its manifest and the tiles loaded so far, changed in memory.
#[derive(Debug)]
pub struct TerrainDocument {
    path: PathBuf,
    /// The manifest, with the hashes of the tiles as last saved.
    manifest: TerrainManifest,
    tiles: HashMap<(u32, u32), TileData>,
    /// Tiles changed since the terrain was opened; streamed worlds load them from memory.
    edited: BTreeSet<(u32, u32)>,
}

impl TerrainDocument {
    fn open(path: PathBuf) -> Result<Self, String> {
        let manifest = TerrainManifest::load(&path).map_err(|e| e.to_string())?;
        Ok(Self {
            path,
            manifest,
            tiles: HashMap::new(),
            edited: BTreeSet::new(),
        })
    }

    pub fn manifest(&self) -> &TerrainManifest {
        &self.manifest
    }

    /// The tiles changed since the terrain was opened.
    pub fn edited_tiles(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.edited.iter().copied()
    }

    /// Loads a tile from its file, if it isn't loaded yet.
    pub(crate) fn load(&mut self, x: u32, z: u32) -> Result<(), String> {
        if !self.tiles.contains_key(&(x, z)) {
            let tile = load_tile(&self.path, &self.manifest, x, z).map_err(|e| e.to_string())?;
            self.tiles.insert((x, z), tile);
        }
        Ok(())
    }

    /// The manifest's full path.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// A loaded tile.
    pub(crate) fn tile(&self, tile: (u32, u32)) -> &TileData {
        &self.tiles[&tile]
    }

    /// Replaces a tile (rebuilt from the stack), marking it edited.
    pub(crate) fn replace_tile(&mut self, tile: (u32, u32), data: TileData) {
        self.tiles.insert(tile, data);
        self.edited.insert(tile);
    }

    /// Replaces the layer stack; saving writes it into the manifest.
    pub(crate) fn set_stack(&mut self, stack: Vec<ackee_engine::terrain::StackLayer>) {
        self.manifest.stack = stack;
    }

    pub(crate) fn load_all_tiles(&mut self) -> Result<(), String> {
        self.load_all()
    }

    fn load_all(&mut self) -> Result<(), String> {
        for (x, z) in self.manifest.tile_coords() {
            self.load(x, z)?;
        }
        Ok(())
    }

    fn tile_mut(&mut self, tile: (u32, u32)) -> &mut TileData {
        self.tiles.get_mut(&tile).expect("the tile was loaded")
    }

    /// The height sample at a vertex of the whole terrain's grid (tiles loaded).
    fn vertex_height(&self, gx: u32, gz: u32) -> u16 {
        let (tx, column) = primary(gx, self.manifest.tiles.0);
        let (tz, row) = primary(gz, self.manifest.tiles.1);
        self.tiles[&(tx, tz)].height(column, row)
    }

    fn vertex_splat(&self, gx: u32, gz: u32) -> [u8; MAX_LAYERS] {
        let (tx, column) = primary(gx, self.manifest.tiles.0);
        let (tz, row) = primary(gz, self.manifest.tiles.1);
        self.tiles[&(tx, tz)].splat(column, row)
    }

    /// Changes a vertex of the whole grid in every tile that has it.
    fn set_vertex(&mut self, gx: u32, gz: u32, mut change: impl FnMut(&mut TileData, u32, u32)) {
        let (width, depth) = self.manifest.tiles;
        for (tx, column) in containing(gx, width) {
            for (tz, row) in containing(gz, depth) {
                change(self.tile_mut((tx, tz)), column, row);
            }
        }
    }

    /// Writes the edited tiles whose content differs from their files, then the manifest's new
    /// hashes (keeping the rest of the manifest file as it is on disk). Returns the tiles
    /// written.
    fn save(&mut self) -> Result<Vec<(u32, u32)>, String> {
        let mut written = Vec::new();
        if self.manifest.pages_per_tile() > 1 {
            // Larger tiles (Phase 55b): a stored tile is written whole, from all its pages,
            // so the pages of an edited one that were never loaded are read first.
            let stored: BTreeSet<(u32, u32)> = self
                .edited
                .iter()
                .map(|&(x, z)| self.manifest.stored_tile_of(x, z).0)
                .collect();
            for (x, z) in stored {
                let pages = self.manifest.pages_of(x, z);
                for &(px, pz) in &pages {
                    self.load(px, pz)?;
                }
                let data: Vec<TileData> = pages.iter().map(|p| self.tiles[p].clone()).collect();
                let bytes = ackee_engine::terrain::encode_pages(self.manifest.tile_cells, &data);
                let hash = ackee_engine::vfs::content_hash(&bytes);
                let file = tile_path(&self.path, x, z);
                if Some(hash) != self.manifest.stored_hash(x, z) || !file.is_file() {
                    if let Some(dir) = file.parent() {
                        std::fs::create_dir_all(dir)
                            .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
                    }
                    std::fs::write(&file, &bytes)
                        .map_err(|e| format!("cannot write `{}`: {e}", file.display()))?;
                    written.extend(pages.iter().copied());
                }
                for &(px, pz) in &pages {
                    let index = self.manifest.tile_index(px, pz);
                    self.manifest.hashes[index] = hash;
                }
            }
        }
        let pages_are_tiles = self.manifest.pages_per_tile() == 1;
        for &(x, z) in self.edited.iter().filter(|_| pages_are_tiles) {
            let Some(tile) = self.tiles.get(&(x, z)) else {
                continue;
            };
            let bytes = tile.encode();
            let hash = ackee_engine::vfs::content_hash(&bytes);
            let index = self.manifest.tile_index(x, z);
            let file = tile_path(&self.path, x, z);
            if hash != self.manifest.hashes[index] || !file.is_file() {
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir)
                        .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
                }
                std::fs::write(&file, &bytes)
                    .map_err(|e| format!("cannot write `{}`: {e}", file.display()))?;
                written.push((x, z));
            }
            self.manifest.hashes[index] = hash;
        }
        let mut manifest = match TerrainManifest::load(&self.path) {
            Ok(on_disk) if on_disk.tiles == self.manifest.tiles => on_disk,
            _ => self.manifest.clone(),
        };
        manifest.hashes.clone_from(&self.manifest.hashes);
        manifest.stack.clone_from(&self.manifest.stack);
        let text = manifest.to_ron();
        if std::fs::read_to_string(&self.path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&self.path, text)
                .map_err(|e| format!("cannot write `{}`: {e}", self.path.display()))?;
        }
        self.manifest = manifest;
        Ok(written)
    }
}

impl TileSource for TerrainDocument {
    fn tiles(&self) -> (u32, u32) {
        self.manifest.tiles
    }

    fn tile(&self, x: u32, z: u32) -> Option<&TileData> {
        self.tiles.get(&(x, z))
    }
}

/// The tile that holds a vertex of the whole grid along one axis (the one on the + side at a
/// shared edge), and the vertex's index in it.
fn primary(g: u32, tiles: u32) -> (u32, u32) {
    let tile = (g / CELL_RESOLUTION).min(tiles - 1);
    (tile, g - tile * CELL_RESOLUTION)
}

/// Every tile that has a vertex of the whole grid along one axis (two at a shared edge).
fn containing(g: u32, tiles: u32) -> Vec<(u32, u32)> {
    let mut found = vec![primary(g, tiles)];
    if g.is_multiple_of(CELL_RESOLUTION) && g > 0 && g / CELL_RESOLUTION < tiles {
        found.push((g / CELL_RESOLUTION - 1, CELL_RESOLUTION));
    }
    found
}

/// Where a terrain entity's vertex grid is in the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    pub(crate) layout: TerrainLayout,
    /// The terrain entity's world translation.
    pub(crate) origin: Vec3,
}

impl Placement {
    /// Vertices of the whole grid along X and Z.
    fn vertices(&self) -> (u32, u32) {
        (
            self.layout.tiles.0 * CELL_RESOLUTION + 1,
            self.layout.tiles.1 * CELL_RESOLUTION + 1,
        )
    }

    /// A world point in grid coordinates (vertices, fractional).
    fn grid_point(&self, point: Vec3) -> (f32, f32) {
        let [width, depth] = self.layout.extent();
        let cell = self.layout.cell_size();
        (
            (point.x - self.origin.x + width / 2.0) / cell,
            (point.z - self.origin.z + depth / 2.0) / cell,
        )
    }

    /// A world point in the terrain's space (relative to its entity).
    fn local(&self, point: Vec3) -> Vec3 {
        point - self.origin
    }
}

// ----- Strokes -------------------------------------------------------------------------------

/// A brush stroke in progress.
#[derive(Debug)]
pub struct TerrainStroke {
    entity: Entity,
    asset: PathBuf,
    placement: Placement,
    tool: BrushTool,
    /// Where the stroke started, in grid coordinates.
    start: (f32, f32),
    /// The ground height (in samples) where the stroke started.
    start_height: f32,
    /// The tiles the stroke touched as they were before it, with the rectangle it changed.
    before: BTreeMap<(u32, u32), (TileData, TileRect)>,
    /// Tiles whose trees the stroke changed.
    trees: BTreeSet<(u32, u32)>,
    /// Where its height dabs run (the editor's tool device when the stroke began).
    device: ackee_gpu_jobs::ToolDevice,
}

impl TerrainStroke {
    /// A vertex's height before the stroke.
    fn original_height(&self, doc: &TerrainDocument, gx: u32, gz: u32) -> u16 {
        let (tx, column) = primary(gx, doc.manifest.tiles.0);
        let (tz, row) = primary(gz, doc.manifest.tiles.1);
        match self.before.get(&(tx, tz)) {
            Some((tile, _)) => tile.height(column, row),
            None => doc.vertex_height(gx, gz),
        }
    }
}

/// SplitMix64.
fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn lattice_hash(x: i64, z: i64, seed: u64) -> u64 {
    mix(seed
        ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ mix((z as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)))
}

/// A number from 0 to 1 drawn from a hash.
fn unit(hash: u64, index: u64) -> f32 {
    (mix(hash.wrapping_add(index)) >> 40) as f32 / (1u64 << 24) as f32
}

/// Smooth value noise from -1 to 1, two octaves.
pub fn value_noise(x: f32, z: f32, seed: u64) -> f32 {
    let octave = |x: f32, z: f32, seed: u64| {
        let (x0, z0) = (x.floor(), z.floor());
        let (fx, fz) = (x - x0, z - z0);
        let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
        let corner = |dx: i64, dz: i64| {
            unit(lattice_hash(x0 as i64 + dx, z0 as i64 + dz, seed), 0) * 2.0 - 1.0
        };
        let top = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * sx;
        let bottom = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * sx;
        top + (bottom - top) * sz
    };
    0.65 * octave(x, z, seed) + 0.35 * octave(x * 2.0 + 17.3, z * 2.0 - 9.1, seed ^ 0x5bd1)
}

/// One dab of a height brush (raise, lower, smooth, flatten, noise) over a rectangle of the
/// terrain's vertices: what it reads and what it writes, apart from the tiles, so the dab can
/// run on the CPU ([`height_dab`]) or as a compute dab on the GPU (Phase 57f,
/// `terrain_gpu::height_dab_gpu`) to the same heights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightDab {
    pub brush: Brush,
    /// The brush's centre in grid coordinates (vertices).
    pub center: (f32, f32),
    /// Metres between vertices.
    pub cell: f32,
    /// The dab's strength times its amount, at most one.
    pub rate: f32,
    /// Height samples a metre.
    pub samples_per_meter: f32,
    /// The ground height (in samples) where the stroke started, for flattening.
    pub start_height: f32,
    /// The terrain's vertices along X and Z, for smoothing's neighbours.
    pub vertices: (u32, u32),
    /// The vertices the dab may change: first X, first Z, last X, last Z, inclusive.
    pub rect: [u32; 4],
}

/// The heights a height brush's dab gives the vertices it changes, from the heights before it
/// (`height`, which smoothing reads a vertex beyond the rectangle): each vertex with its new
/// height, in row order. The CPU's dab, and the reference the GPU's is held to.
pub fn height_dab(dab: &HeightDab, height: impl Fn(u32, u32) -> u16) -> Vec<(u32, u32, u16)> {
    let brush = &dab.brush;
    let (center, cell, rate, samples_per_meter) =
        (dab.center, dab.cell, dab.rate, dab.samples_per_meter);
    let (vertices_x, vertices_z) = dab.vertices;
    let [gx0, gz0, gx1, gz1] = dab.rect;
    let distance = |gx: f32, gz: f32, to: (f32, f32)| {
        ((gx - to.0).powi(2) + (gz - to.1).powi(2)).sqrt() * cell
    };
    let mut updates = Vec::new();
    for gz in gz0..=gz1 {
        for gx in gx0..=gx1 {
            let w = brush.weight(distance(gx as f32, gz as f32, center));
            if w <= 0.0 {
                continue;
            }
            let h = f32::from(height(gx, gz));
            let new = match brush.tool {
                BrushTool::Raise => h + w * rate * RAISE_METERS * samples_per_meter,
                BrushTool::Lower => h - w * rate * RAISE_METERS * samples_per_meter,
                BrushTool::Smooth => {
                    let mut sum = 0.0;
                    let mut count = 0.0;
                    for dz in -1i64..=1 {
                        for dx in -1i64..=1 {
                            let (nx, nz) = (i64::from(gx) + dx, i64::from(gz) + dz);
                            if nx >= 0
                                && nz >= 0
                                && nx < i64::from(vertices_x)
                                && nz < i64::from(vertices_z)
                            {
                                sum += f32::from(height(nx as u32, nz as u32));
                                count += 1.0;
                            }
                        }
                    }
                    h + (sum / count - h) * (w * rate).min(1.0)
                }
                BrushTool::Flatten => h + (dab.start_height - h) * (w * rate).min(1.0),
                _ => {
                    let n = value_noise(
                        gx as f32 * cell / brush.noise_size.max(1e-3),
                        gz as f32 * cell / brush.noise_size.max(1e-3),
                        brush.seed,
                    );
                    h + n * w * rate * RAISE_METERS * samples_per_meter
                }
            };
            updates.push((gx, gz, new.round().clamp(0.0, 65535.0) as u16));
        }
    }
    updates
}

/// Tiles with the rectangle changed in each.
type TileChanges = Vec<((u32, u32), TileRect)>;

/// Applies one dab. Returns each changed tile with the rectangle this dab changed in it.
fn dab(
    doc: &mut TerrainDocument,
    stroke: &mut TerrainStroke,
    brush: &Brush,
    center: (f32, f32),
    amount: f32,
) -> Result<TileChanges, String> {
    let placement = stroke.placement;
    let layout = placement.layout;
    let cell = layout.cell_size();
    let samples_per_meter = f32::from(u16::MAX) / layout.height_scale.max(1e-3);
    let radius = brush.radius.max(cell) / cell;
    let (vertices_x, vertices_z) = placement.vertices();
    let (tiles_x, tiles_z) = layout.tiles;

    // The grid rectangle the dab can change (a ramp's whole segment).
    let (mut min_x, mut max_x, mut min_z, mut max_z) = (center.0, center.0, center.1, center.1);
    if brush.tool == BrushTool::Ramp {
        min_x = min_x.min(stroke.start.0);
        max_x = max_x.max(stroke.start.0);
        min_z = min_z.min(stroke.start.1);
        max_z = max_z.max(stroke.start.1);
    }
    let gx0 = (min_x - radius).floor().max(0.0) as i64;
    let gz0 = (min_z - radius).floor().max(0.0) as i64;
    let gx1 = ((max_x + radius).ceil() as i64).min(i64::from(vertices_x - 1));
    let gz1 = ((max_z + radius).ceil() as i64).min(i64::from(vertices_z - 1));
    if gx0 > gx1 || gz0 > gz1 {
        return Ok(Vec::new());
    }
    let tile_range = |g0: i64, g1: i64, tiles: u32| {
        let first = ((g0 - i64::from(CELL_RESOLUTION)).max(0) + i64::from(CELL_RESOLUTION) - 1)
            / i64::from(CELL_RESOLUTION);
        let last = (g1 / i64::from(CELL_RESOLUTION)).min(i64::from(tiles) - 1);
        first as u32..=last as u32
    };
    // Smoothing reads one vertex beyond the rectangle.
    let read = |g: i64| g.max(1) - 1;
    let tiles: Vec<(u32, u32)> = tile_range(read(gz0), gz1 + 1, tiles_z)
        .flat_map(|tz| tile_range(read(gx0), gx1 + 1, tiles_x).map(move |tx| (tx, tz)))
        .collect();
    for &(tx, tz) in &tiles {
        doc.load(tx, tz)?;
        if let std::collections::btree_map::Entry::Vacant(slot) = stroke.before.entry((tx, tz)) {
            let nothing = TileRect {
                column: 0,
                row: 0,
                width: 0,
                height: 0,
            };
            slot.insert((doc.tiles[&(tx, tz)].clone(), nothing));
        }
    }
    let distance = |gx: f32, gz: f32, to: (f32, f32)| {
        ((gx - to.0).powi(2) + (gz - to.1).powi(2)).sqrt() * cell
    };
    let vertices =
        || (gz0..=gz1).flat_map(move |gz| (gx0..=gx1).map(move |gx| (gx as u32, gz as u32)));
    let cells = || {
        let cx1 = gx1.min(i64::from(vertices_x) - 2);
        let cz1 = gz1.min(i64::from(vertices_z) - 2);
        (gz0..=cz1).flat_map(move |cz| (gx0..=cx1).map(move |cx| (cx as u32, cz as u32)))
    };
    let set_cell =
        |doc: &mut TerrainDocument, cx: u32, cz: u32, change: &dyn Fn(&mut TileData, u32, u32)| {
            let (tx, column) = primary(cx, tiles_x);
            let (tz, row) = primary(cz, tiles_z);
            // A cell's own tile: its index is below the tile's last vertex.
            let (tx, column) = if column == CELL_RESOLUTION {
                (tx, column - 1)
            } else {
                (tx, column)
            };
            let (tz, row) = if row == CELL_RESOLUTION {
                (tz, row - 1)
            } else {
                (tz, row)
            };
            change(doc.tile_mut((tx, tz)), column, row);
        };
    let strength = brush.strength.clamp(0.0, 1.0);
    let rate = (strength * amount.max(0.0)).min(1.0);

    match brush.tool {
        BrushTool::Raise
        | BrushTool::Lower
        | BrushTool::Smooth
        | BrushTool::Flatten
        | BrushTool::Noise => {
            let height_dab = HeightDab {
                brush: *brush,
                center,
                cell,
                rate,
                samples_per_meter,
                start_height: stroke.start_height,
                vertices: (vertices_x, vertices_z),
                rect: [gx0 as u32, gz0 as u32, gx1 as u32, gz1 as u32],
            };
            let height = |gx: u32, gz: u32| doc.vertex_height(gx, gz);
            let updates = match stroke.device {
                ackee_gpu_jobs::ToolDevice::Gpu => {
                    crate::terrain_gpu::height_dab_on(&height_dab, height)
                }
                _ => self::height_dab(&height_dab, height),
            };
            for (gx, gz, height) in updates {
                doc.set_vertex(gx, gz, |tile, c, r| tile.set_height(c, r, height));
            }
        }
        BrushTool::Ramp => {
            // Recomputed from the heights before the stroke every dab: undo what earlier dabs did.
            for (tile, (original, rect)) in &stroke.before {
                if rect.is_empty() {
                    continue;
                }
                let target = doc.tile_mut(*tile);
                for (c, r) in rect_points(*rect) {
                    target.set_height(c, r, original.height(c, r));
                }
            }
            let (ax, az) = stroke.start;
            let (bx, bz) = center;
            let clamp_grid = |g: f32, max: u32| (g.round().max(0.0) as u32).min(max - 1);
            let start_height = stroke.start_height;
            let end_height = f32::from(stroke.original_height(
                doc,
                clamp_grid(bx, vertices_x),
                clamp_grid(bz, vertices_z),
            ));
            let length_squared = (bx - ax).powi(2) + (bz - az).powi(2);
            let mut updates = Vec::new();
            for (gx, gz) in vertices() {
                let (px, pz) = (gx as f32, gz as f32);
                let t = if length_squared > 0.0 {
                    (((px - ax) * (bx - ax) + (pz - az) * (bz - az)) / length_squared)
                        .clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let nearest = (ax + (bx - ax) * t, az + (bz - az) * t);
                let w = brush.weight(distance(px, pz, nearest));
                if w <= 0.0 {
                    continue;
                }
                let base = f32::from(stroke.original_height(doc, gx, gz));
                let target = start_height + (end_height - start_height) * t;
                let new = base + (target - base) * w * strength;
                updates.push((gx, gz, new.round().clamp(0.0, 65535.0) as u16));
            }
            for (gx, gz, height) in updates {
                doc.set_vertex(gx, gz, |tile, c, r| tile.set_height(c, r, height));
            }
        }
        BrushTool::Paint { layer } => {
            if layer >= doc.manifest.layers.len() {
                return Err(format!("the terrain has no layer {layer}"));
            }
            let mut updates = Vec::new();
            for (gx, gz) in vertices() {
                let w = brush.weight(distance(gx as f32, gz as f32, center));
                if w <= 0.0 {
                    continue;
                }
                let mut weights = doc.vertex_splat(gx, gz).map(f32::from);
                let total: f32 = weights.iter().sum();
                if total <= 0.0 {
                    weights[0] = 255.0;
                } else {
                    weights.iter_mut().for_each(|v| *v *= 255.0 / total);
                }
                let painted = (weights[layer] + w * rate * 255.0).min(255.0);
                let others = 255.0 - weights[layer];
                let remaining = 255.0 - painted;
                for (index, value) in weights.iter_mut().enumerate() {
                    *value = if index == layer {
                        painted
                    } else if others > 0.0 {
                        *value * remaining / others
                    } else {
                        0.0
                    };
                }
                updates.push((gx, gz, weights.map(|v| v.round().clamp(0.0, 255.0) as u8)));
            }
            for (gx, gz, weights) in updates {
                doc.set_vertex(gx, gz, |tile, c, r| tile.set_splat(c, r, weights));
            }
        }
        BrushTool::Hole | BrushTool::FillHole => {
            let hole = brush.tool == BrushTool::Hole;
            for (cx, cz) in cells() {
                let w = brush.weight(distance(cx as f32 + 0.5, cz as f32 + 0.5, center));
                if w >= 0.5 {
                    set_cell(doc, cx, cz, &|tile, c, r| tile.set_hole(c, r, hole));
                }
            }
        }
        BrushTool::Grass | BrushTool::EraseGrass => {
            let sign = if brush.tool == BrushTool::Grass {
                1.0
            } else {
                -1.0
            };
            for (cx, cz) in cells() {
                let w = brush.weight(distance(cx as f32 + 0.5, cz as f32 + 0.5, center));
                if w <= 0.0 {
                    continue;
                }
                let change = sign * w * rate * 255.0;
                set_cell(doc, cx, cz, &|tile, c, r| {
                    let density = (f32::from(tile.density(c, r)) + change)
                        .round()
                        .clamp(0.0, 255.0);
                    tile.set_density(c, r, density as u8);
                });
            }
        }
        BrushTool::Trees { layer } => {
            if usize::from(layer) >= doc.manifest.trees.len() {
                return Err(format!("the terrain's manifest has no tree layer {layer}"));
            }
            let spacing = (brush.spacing / cell).max(1.0);
            // Trees already there, in grid coordinates.
            let mut existing: Vec<(f32, f32)> = tiles
                .iter()
                .flat_map(|&(tx, tz)| {
                    doc.tiles[&(tx, tz)].trees().iter().map(move |tree| {
                        (
                            (tx * CELL_RESOLUTION) as f32 + tree.column,
                            (tz * CELL_RESOLUTION) as f32 + tree.row,
                        )
                    })
                })
                .collect();
            let lattice =
                |min: f32, max: f32| (min / spacing).floor() as i64..=(max / spacing).ceil() as i64;
            let seed = brush.seed ^ (u64::from(layer) << 56);
            for j in lattice(center.1 - radius, center.1 + radius) {
                for i in lattice(center.0 - radius, center.0 + radius) {
                    let hash = lattice_hash(i, j, seed);
                    let px = (i as f32 + unit(hash, 1)) * spacing;
                    let pz = (j as f32 + unit(hash, 2)) * spacing;
                    let w = brush.weight(distance(px, pz, center));
                    if w <= 0.0 || unit(hash, 3) >= w * strength {
                        continue;
                    }
                    let limit_x = (vertices_x - 1) as f32;
                    let limit_z = (vertices_z - 1) as f32;
                    if !(0.0..limit_x).contains(&px) || !(0.0..limit_z).contains(&pz) {
                        continue;
                    }
                    let too_close = existing.iter().any(|&(ex, ez)| {
                        (ex - px).powi(2) + (ez - pz).powi(2) < (spacing * 0.5).powi(2)
                    });
                    if too_close {
                        continue;
                    }
                    let tx = ((px / CELL_RESOLUTION as f32) as u32).min(tiles_x - 1);
                    let tz = ((pz / CELL_RESOLUTION as f32) as u32).min(tiles_z - 1);
                    let column = px - (tx * CELL_RESOLUTION) as f32;
                    let row = pz - (tz * CELL_RESOLUTION) as f32;
                    let tile = doc.tile_mut((tx, tz));
                    let cell_column = (column as u32).min(CELL_RESOLUTION - 1);
                    let cell_row = (row as u32).min(CELL_RESOLUTION - 1);
                    if tile.is_hole(cell_column, cell_row) || tile.trees().len() >= MAX_TREES {
                        continue;
                    }
                    let mut trees = tile.trees().to_vec();
                    trees.push(TreeInstance {
                        column,
                        row,
                        yaw: unit(hash, 4) * std::f32::consts::TAU,
                        scale: 0.8 + 0.4 * unit(hash, 5),
                        layer,
                    });
                    tile.set_trees(trees);
                    existing.push((px, pz));
                    stroke.trees.insert((tx, tz));
                }
            }
        }
        BrushTool::EraseTrees => {
            for &(tx, tz) in &tiles {
                let tile = doc.tile_mut((tx, tz));
                let kept: Vec<TreeInstance> = tile
                    .trees()
                    .iter()
                    .copied()
                    .filter(|tree| {
                        let gx = (tx * CELL_RESOLUTION) as f32 + tree.column;
                        let gz = (tz * CELL_RESOLUTION) as f32 + tree.row;
                        brush.weight(distance(gx, gz, center)) <= 0.0
                    })
                    .collect();
                if kept.len() != tile.trees().len() {
                    tile.set_trees(kept);
                    stroke.trees.insert((tx, tz));
                }
            }
        }
    }

    // The rectangle of this dab in each tile (cells reach one vertex further).
    let mut changed = Vec::new();
    for &(tx, tz) in &tiles {
        let (base_x, base_z) = (
            i64::from(tx * CELL_RESOLUTION),
            i64::from(tz * CELL_RESOLUTION),
        );
        let Some(rect) = TileRect::from_corners(
            gx0 - base_x,
            gz0 - base_z,
            gx1 + 1 - base_x,
            gz1 + 1 - base_z,
        ) else {
            continue;
        };
        let entry = stroke.before.get_mut(&(tx, tz)).expect("snapshotted above");
        entry.1 = entry.1.union(&rect);
        changed.push(((tx, tz), rect));
    }
    Ok(changed)
}

// ----- The editor ------------------------------------------------------------------------------

impl Editor {
    /// An entity's terrain, if it has one.
    pub fn terrain_desc(&self, entity: Entity) -> Option<TerrainDesc> {
        self.description(entity)?.terrain
    }

    /// The entities with terrains.
    pub fn terrain_entities(&self) -> Vec<Entity> {
        self.hierarchy()
            .iter()
            .map(|row| row.entity)
            .filter(|&entity| self.terrain_desc(entity).is_some())
            .collect()
    }

    /// The terrain document of a manifest (in the asset directory), opened on first use.
    pub fn terrain_document(&mut self, asset: &Path) -> Result<&mut TerrainDocument, String> {
        if !self.terrains.contains_key(asset) {
            let document = TerrainDocument::open(self.asset_root().join(asset))?;
            self.terrains.insert(asset.to_path_buf(), document);
        }
        Ok(self.terrains.get_mut(asset).expect("just opened"))
    }

    /// An entity's terrain manifest path and where its grid is.
    pub(crate) fn terrain_placement(
        &mut self,
        entity: Entity,
    ) -> Result<(PathBuf, Placement), String> {
        let desc = self
            .terrain_desc(entity)
            .ok_or("the entity has no terrain")?;
        let origin = self
            .world_transform(entity)
            .map_or(Vec3::ZERO, |t| t.translation);
        let asset = PathBuf::from(&desc.asset);
        let layout = TerrainLayout {
            tiles: self.terrain_document(&asset)?.manifest().tiles,
            world_size: desc.world_size,
            height_scale: desc.height_scale,
        };
        Ok((asset, Placement { layout, origin }))
    }

    /// An entity's terrain manifest as the editor has it.
    pub fn terrain_manifest(&mut self, entity: Entity) -> Result<TerrainManifest, String> {
        let (asset, _) = self.terrain_placement(entity)?;
        Ok(self.terrain_document(&asset)?.manifest().clone())
    }

    /// A tile of an entity's terrain as the editor has it (with unsaved edits).
    pub fn terrain_tile(&mut self, entity: Entity, x: u32, z: u32) -> Result<TileData, String> {
        let (asset, _) = self.terrain_placement(entity)?;
        let doc = self.terrain_document(&asset)?;
        let (width, depth) = doc.manifest.tiles;
        if x >= width || z >= depth {
            return Err(format!("the terrain has no tile ({x}, {z})"));
        }
        doc.load(x, z)?;
        Ok(doc.tiles[&(x, z)].clone())
    }

    /// The ground height (world Y) of an entity's terrain under world X and Z, with unsaved
    /// edits.
    pub fn terrain_height(&mut self, entity: Entity, x: f32, z: f32) -> Option<f32> {
        let (asset, placement) = self.terrain_placement(entity).ok()?;
        let local = placement.local(Vec3::new(x, 0.0, z));
        let tile = placement.layout.tile_at(local.x, local.z)?;
        let doc = self.terrain_document(&asset).ok()?;
        doc.load(tile.0, tile.1).ok()?;
        TerrainQuery::new(placement.layout, &*doc)
            .height_at(local.x, local.z)
            .map(|h| h + placement.origin.y)
    }

    /// Where a ray first meets any terrain's ground: the terrain entity and the point.
    pub fn terrain_hit(&mut self, ray: &Ray) -> Option<(Entity, Vec3)> {
        let mut best: Option<(f32, Entity)> = None;
        for entity in self.terrain_entities() {
            let Ok((asset, placement)) = self.terrain_placement(entity) else {
                continue;
            };
            let Ok(doc) = self.terrain_document(&asset) else {
                continue;
            };
            if let Some(t) = march(doc, &placement, ray)
                && best.is_none_or(|(nearest, _)| t < nearest)
            {
                best = Some((t, entity));
            }
        }
        best.map(|(t, entity)| (entity, ray.origin + ray.direction * t))
    }

    /// Whether a brush stroke is in progress.
    pub fn terrain_stroke_active(&self) -> bool {
        self.terrain_stroke.is_some()
    }

    /// One dab of a brush stroke on an entity's terrain at a world position (on the ground).
    /// `amount` scales the brush's strength for this dab (the UI passes the frame time times a
    /// rate); ramps ignore it. The first dab starts a stroke; a dab with another terrain or tool
    /// finishes the running stroke first.
    pub fn terrain_dab(
        &mut self,
        entity: Entity,
        brush: &Brush,
        position: Vec3,
        amount: f32,
    ) -> Result<(), String> {
        self.require_editing()?;
        if self
            .terrain_stroke
            .as_ref()
            .is_some_and(|s| s.entity != entity || s.tool != brush.tool)
        {
            self.finish_terrain_stroke();
        }
        let (asset, placement) = self.terrain_placement(entity)?;
        let center = placement.grid_point(position);
        let mut stroke = match self.terrain_stroke.take() {
            Some(stroke) => stroke,
            None => {
                let doc = self.terrain_document(&asset)?;
                let (vx, vz) = placement.vertices();
                let gx = (center.0.round().max(0.0) as u32).min(vx - 1);
                let gz = (center.1.round().max(0.0) as u32).min(vz - 1);
                let (tx, _) = primary(gx, placement.layout.tiles.0);
                let (tz, _) = primary(gz, placement.layout.tiles.1);
                doc.load(tx, tz)?;
                TerrainStroke {
                    entity,
                    asset: asset.clone(),
                    placement,
                    tool: brush.tool,
                    start: center,
                    start_height: f32::from(doc.vertex_height(gx, gz)),
                    before: BTreeMap::new(),
                    trees: BTreeSet::new(),
                    device: self.tool_device,
                }
            }
        };
        let doc = self.terrains.get_mut(&asset).expect("opened above");
        let result = dab(doc, &mut stroke, brush, center, amount);
        self.terrain_stroke = Some(stroke);
        let changed = result?;
        self.upload_terrain_regions(&asset, &changed);
        Ok(())
    }

    /// Ends the brush stroke in progress: it becomes one undo step, and streamed worlds take
    /// the edited tiles.
    pub fn finish_terrain_stroke(&mut self) {
        let Some(stroke) = self.terrain_stroke.take() else {
            return;
        };
        let Some(doc) = self.terrains.get_mut(&stroke.asset) else {
            return;
        };
        let touched: Vec<((u32, u32), TileData)> = stroke
            .before
            .iter()
            .filter(|(tile, (original, rect))| !rect.is_empty() && doc.tiles[*tile] != *original)
            .map(|(tile, (original, _))| (*tile, original.clone()))
            .collect();
        // On a stacked terrain the stroke also goes into the selected paint layer, and the
        // tiles round it become the stack's evaluation (which they already are unless a layer
        // above the selected one changes the same ground).
        let (stack_edit, evaluated) = if touched.is_empty() {
            (None, Vec::new())
        } else {
            self.record_stroke_in_layer(&stroke.asset, &touched)
        };
        let Some(doc) = self.terrains.get_mut(&stroke.asset) else {
            return;
        };
        let mut patches = Vec::new();
        let mut tiles = Vec::new();
        for (&tile, (original, rect)) in &stroke.before {
            if rect.is_empty() {
                continue;
            }
            // A tile the stack's evaluation changed again changed anywhere.
            let rect = if evaluated.iter().any(|(t, _)| *t == tile) {
                TileRect::FULL
            } else {
                *rect
            };
            let trees = stroke.trees.contains(&tile) || rect == TileRect::FULL;
            let current = &doc.tiles[&tile];
            let edit = Edit::TerrainPatch {
                terrain: stroke.asset.clone(),
                tile,
                rect,
                before: TerrainPatchData::capture(original, rect, trees),
                after: TerrainPatchData::capture(current, rect, trees),
            };
            if !edit.is_noop() {
                doc.edited.insert(tile);
                tiles.push((tile, rect));
                patches.push(edit);
            }
        }
        // Neighbours the stroke did not touch whose edges the evaluation changed.
        for (tile, old) in &evaluated {
            if stroke.before.contains_key(tile) {
                continue;
            }
            let current = &doc.tiles[tile];
            patches.push(Edit::TerrainPatch {
                terrain: stroke.asset.clone(),
                tile: *tile,
                rect: TileRect::FULL,
                before: TerrainPatchData::capture(old, TileRect::FULL, true),
                after: TerrainPatchData::capture(current, TileRect::FULL, true),
            });
            doc.edited.insert(*tile);
            tiles.push((*tile, TileRect::FULL));
        }
        self.refresh_terrain_tiles(&stroke.asset, &tiles, false);
        if let Some(edit) = stack_edit {
            patches.push(edit);
        }
        let label = stroke.tool.label();
        match patches.len() {
            0 => {}
            1 => self
                .history
                .push(patches.pop().expect("one patch"), label, None),
            _ => self.history.push(Edit::Batch(patches), label, None),
        }
    }

    /// Applies a terrain patch (from undo, redo or a batch) to the editor's terrain.
    pub(crate) fn apply_terrain_patch(
        &mut self,
        terrain: &Path,
        tile: (u32, u32),
        rect: TileRect,
        data: &TerrainPatchData,
    ) -> Result<(), String> {
        let doc = self.terrain_document(terrain)?;
        let (width, depth) = doc.manifest.tiles;
        if tile.0 >= width || tile.1 >= depth {
            return Err(format!("the terrain has no tile ({}, {})", tile.0, tile.1));
        }
        doc.load(tile.0, tile.1)?;
        data.restore(doc.tile_mut(tile), rect)?;
        doc.edited.insert(tile);
        self.refresh_terrain_tiles(terrain, &[(tile, rect)], true);
        Ok(())
    }

    /// Writes changed rectangles of a terrain's tiles to the GPU (while a stroke runs).
    fn upload_terrain_regions(&mut self, asset: &Path, changed: &[((u32, u32), TileRect)]) {
        let full = self.asset_root().join(asset);
        let Some(doc) = self.terrains.get(asset) else {
            return;
        };
        let world = &mut self.world;
        if ackee_engine::render::is_headless(world) {
            return;
        }
        let handles: Vec<_> = world
            .query_ref::<(&Terrain, &ackee_engine::render::TerrainRenderer)>()
            .filter(|(terrain, _)| terrain.asset == full)
            .map(|(_, renderer)| renderer.terrain)
            .collect();
        let renderer = world
            .resource_mut::<ackee_engine::render::Renderer>()
            .expect("checked above");
        for handle in handles {
            for &(tile, rect) in changed {
                renderer.update_terrain_tile_region(
                    handle,
                    tile.0,
                    tile.1,
                    &doc.tiles[&tile],
                    rect,
                );
            }
        }
    }

    /// Gives every streamed copy of a terrain the edited tiles: streamer overrides, the GPU
    /// (the changed rectangles, when `upload` is set), colliders rebuilt and foliage regrown.
    fn refresh_terrain_tiles(
        &mut self,
        asset: &Path,
        tiles: &[((u32, u32), TileRect)],
        upload: bool,
    ) {
        if tiles.is_empty() {
            return;
        }
        let full = self.asset_root().join(asset);
        if upload {
            self.upload_terrain_regions(asset, tiles);
        }
        let Some(doc) = self.terrains.get(asset) else {
            return;
        };
        let world = &mut self.world;
        let entities: Vec<Entity> = world
            .query_ref::<(Entity, &Terrain, &TerrainStream)>()
            .filter(|(_, terrain, _)| terrain.asset == full)
            .map(|(entity, _, _)| entity)
            .collect();
        let coords: Vec<(u32, u32)> = tiles.iter().map(|(tile, _)| *tile).collect();
        for entity in entities {
            if let Some(stream) = world.get_mut::<TerrainStream>(entity) {
                for &(x, z) in &coords {
                    stream
                        .0
                        .set_tile_override(x, z, Arc::new(doc.tiles[&(x, z)].clone()));
                }
            }
            if let Some(physics) = world.resource_mut::<ackee_engine::physics::Physics>() {
                for &tile in &coords {
                    physics.remove_terrain_tile(entity, tile);
                }
            }
            ackee_engine::terrain_foliage::regrow_tiles(world, entity, &coords);
        }
    }

    /// Gives streamed copies, the GPU, physics and foliage a terrain's rebuilt tiles.
    pub(crate) fn refresh_terrain(&mut self, asset: &Path, tiles: &[((u32, u32), TileRect)]) {
        self.refresh_terrain_tiles(asset, tiles, true);
    }

    /// Writes every terrain's edited tiles that differ from their files (run by saving the
    /// scene).
    pub(crate) fn save_terrains(&mut self) -> Result<(), String> {
        let mut assets: Vec<PathBuf> = self.terrains.keys().cloned().collect();
        assets.sort();
        for asset in assets {
            let doc = self.terrains.get_mut(&asset).expect("listed");
            let written = doc.save()?;
            if !written.is_empty() {
                ackee_engine::core::log::info!(
                    terrain = %asset.display(),
                    tiles = written.len(),
                    "saved terrain tiles"
                );
            }
        }
        Ok(())
    }

    /// Exports an entity's terrain heights as one heightmap of the whole grid
    /// (`tiles × 256 + 1` samples each way; rows along +Z starting at the −Z edge, columns
    /// along +X): a 16-bit grayscale PNG (`.png`) or little-endian 16-bit RAW (`.raw`, `.r16`).
    pub fn export_heightmap(&mut self, entity: Entity, path: &Path) -> Result<(), String> {
        self.finish_terrain_stroke();
        let (asset, placement) = self.terrain_placement(entity)?;
        let (width, depth) = placement.vertices();
        let doc = self.terrain_document(&asset)?;
        doc.load_all()?;
        let samples: Vec<u16> = (0..depth)
            .flat_map(|gz| (0..width).map(move |gx| (gx, gz)))
            .map(|(gx, gz)| doc.vertex_height(gx, gz))
            .collect();
        match heightmap_format(path)? {
            HeightmapFormat::Png => {
                image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(width, depth, samples)
                    .expect("the sample count matches")
                    .save(path)
                    .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
            }
            HeightmapFormat::Raw => {
                let bytes: Vec<u8> = samples.iter().flat_map(|h| h.to_le_bytes()).collect();
                std::fs::write(path, bytes)
                    .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
            }
        }
    }

    /// Replaces an entity's terrain heights with a heightmap of the whole grid (see
    /// [`export_heightmap`](Self::export_heightmap); 8-bit PNGs are scaled up). One undo step.
    pub fn import_heightmap(&mut self, entity: Entity, path: &Path) -> Result<(), String> {
        self.require_editing()?;
        self.finish_terrain_stroke();
        let (asset, placement) = self.terrain_placement(entity)?;
        let (width, depth) = placement.vertices();
        let samples: Vec<u16> = match heightmap_format(path)? {
            HeightmapFormat::Png => {
                let image = image::open(path)
                    .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?
                    .into_luma16();
                if image.dimensions() != (width, depth) {
                    return Err(format!(
                        "`{}` is {} × {}; this terrain needs a {width} × {depth} heightmap",
                        path.display(),
                        image.width(),
                        image.height()
                    ));
                }
                image.into_raw()
            }
            HeightmapFormat::Raw => {
                let bytes = std::fs::read(path)
                    .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
                let expected = width as usize * depth as usize * 2;
                if bytes.len() != expected {
                    return Err(format!(
                        "`{}` has {} bytes; a {width} × {depth} 16-bit heightmap has {expected}",
                        path.display(),
                        bytes.len()
                    ));
                }
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .collect()
            }
        };
        let doc = self.terrain_document(&asset)?;
        doc.load_all()?;
        let mut patches = Vec::new();
        let mut tiles = Vec::new();
        for (tx, tz) in doc.manifest.tile_coords().collect::<Vec<_>>() {
            let before = doc.tiles[&(tx, tz)].clone();
            let tile = doc.tile_mut((tx, tz));
            for row in 0..=CELL_RESOLUTION {
                for column in 0..=CELL_RESOLUTION {
                    let index = ((tz * CELL_RESOLUTION + row) * width
                        + tx * CELL_RESOLUTION
                        + column) as usize;
                    tile.set_height(column, row, samples[index]);
                }
            }
            if *tile != before {
                let rect = TileRect::FULL;
                patches.push(Edit::TerrainPatch {
                    terrain: asset.clone(),
                    tile: (tx, tz),
                    rect,
                    before: TerrainPatchData::capture(&before, rect, false),
                    after: TerrainPatchData::capture(tile, rect, false),
                });
                doc.edited.insert((tx, tz));
                tiles.push(((tx, tz), rect));
            }
        }
        self.refresh_terrain_tiles(&asset, &tiles, true);
        match patches.len() {
            0 => {}
            1 => self
                .history
                .push(patches.pop().expect("one patch"), "Import heightmap", None),
            _ => self
                .history
                .push(Edit::Batch(patches), "Import heightmap", None),
        }
        Ok(())
    }

    /// Creates a flat terrain of `tiles` with one `ground` layer as
    /// `terrain/<name>.terrain.ron` and adds an entity that places it. Undo removes the entity;
    /// the files stay.
    pub fn create_terrain(
        &mut self,
        name: &str,
        tiles: (u32, u32),
        world_size: f32,
        height_scale: f32,
    ) -> Result<Entity, String> {
        self.require_editing()?;
        let name = name.trim();
        if name.is_empty() || name.contains(['/', '\\', '.']) {
            return Err(format!("`{name}` is not a valid terrain name"));
        }
        if !(1..=MAX_TILES).contains(&tiles.0) || !(1..=MAX_TILES).contains(&tiles.1) {
            return Err(format!(
                "terrains have 1 to {MAX_TILES} tiles along each side"
            ));
        }
        if !(world_size > 0.0 && height_scale > 0.0) {
            return Err("a terrain's size and height scale must be positive".into());
        }
        let relative = format!("terrain/{name}.terrain.ron");
        let full = self.asset_root().join(&relative);
        if full.exists() {
            return Err(format!("`{relative}` already exists"));
        }
        TerrainAsset::new(tiles, vec![TerrainLayer::new("ground")])
            .save(&full)
            .map_err(|e| e.to_string())?;
        self.create(
            EntityDesc {
                name: Some(name.to_owned()),
                terrain: Some(TerrainDesc {
                    asset: relative,
                    world_size,
                    height_scale,
                    ..Default::default()
                }),
                ..Default::default()
            },
            "Create terrain",
        )
    }

    /// The brush's outline on an entity's terrain around a world position: its radius and,
    /// inside it, where it works at full strength, following the ground (the scene view's
    /// preview decal). A ramp in progress also shows its center line.
    pub fn terrain_brush_lines(
        &mut self,
        entity: Entity,
        brush: &Brush,
        position: Vec3,
    ) -> Vec<GizmoLine> {
        let mut lines = Vec::new();
        let mut circle = |editor: &mut Self, radius: f32, shape: GizmoShape| {
            let points: Vec<Vec3> = (0..=OUTLINE_SEGMENTS)
                .map(|i| {
                    let angle = i as f32 / OUTLINE_SEGMENTS as f32 * std::f32::consts::TAU;
                    let x = position.x + radius * angle.cos();
                    let z = position.z + radius * angle.sin();
                    let y = editor.terrain_height(entity, x, z).unwrap_or(position.y);
                    Vec3::new(x, y + OUTLINE_LIFT, z)
                })
                .collect();
            for pair in points.windows(2) {
                lines.push(GizmoLine {
                    from: pair[0],
                    to: pair[1],
                    shape,
                });
            }
        };
        circle(self, brush.radius, GizmoShape::TerrainBrush);
        let hardness = brush.hardness.clamp(0.0, 1.0);
        if hardness > 0.0 && hardness < 1.0 {
            circle(self, brush.radius * hardness, GizmoShape::TerrainBrushInner);
        }
        if brush.tool == BrushTool::Ramp
            && let Some(stroke) = &self.terrain_stroke
            && stroke.entity == entity
        {
            let layout = stroke.placement.layout;
            let [width, depth] = layout.extent();
            let cell = layout.cell_size();
            let start = Vec3::new(
                stroke.placement.origin.x - width / 2.0 + stroke.start.0 * cell,
                stroke.placement.origin.y + layout.height(stroke.start_height as u16),
                stroke.placement.origin.z - depth / 2.0 + stroke.start.1 * cell,
            );
            lines.push(GizmoLine {
                from: start + Vec3::Y * OUTLINE_LIFT,
                to: position + Vec3::Y * OUTLINE_LIFT,
                shape: GizmoShape::TerrainBrushInner,
            });
        }
        lines
    }
}

enum HeightmapFormat {
    Png,
    Raw,
}

fn heightmap_format(path: &Path) -> Result<HeightmapFormat, String> {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => Ok(HeightmapFormat::Png),
        "raw" | "r16" => Ok(HeightmapFormat::Raw),
        _ => Err(format!(
            "`{}`: heightmaps are 16-bit PNG (.png) or RAW (.raw, .r16) files",
            path.display()
        )),
    }
}

/// Where a ray meets a terrain's ground, as a distance along the ray: steps of half a cell
/// through the terrain's bounds, then bisection. Loads the tiles the ray passes over.
fn march(doc: &mut TerrainDocument, placement: &Placement, ray: &Ray) -> Option<f32> {
    let layout = placement.layout;
    let [width, depth] = layout.extent();
    let min = placement.origin - Vec3::new(width / 2.0, 0.0, depth / 2.0);
    let max = placement.origin + Vec3::new(width / 2.0, layout.height_scale, depth / 2.0);
    // The ray's span inside the terrain's box.
    let (mut near, mut far) = (0.0f32, f32::INFINITY);
    for axis in 0..3 {
        let (o, d) = (ray.origin[axis], ray.direction[axis]);
        if d.abs() < 1e-8 {
            if o < min[axis] || o > max[axis] {
                return None;
            }
            continue;
        }
        let (a, b) = ((min[axis] - o) / d, (max[axis] - o) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    if near > far {
        return None;
    }
    let step = (layout.cell_size() * 0.5).max(0.01);
    let below = |doc: &mut TerrainDocument, t: f32| -> Option<bool> {
        let point = placement.local(ray.origin + ray.direction * t);
        let tile = layout.tile_at(point.x, point.z)?;
        doc.load(tile.0, tile.1).ok()?;
        let ground = TerrainQuery::new(layout, &*doc).height_at(point.x, point.z)?;
        Some(point.y <= ground)
    };
    let mut previous = near;
    let mut t = near;
    while t <= far + step {
        if below(doc, t) == Some(true) {
            let (mut low, mut high) = (previous, t);
            for _ in 0..20 {
                let middle = (low + high) / 2.0;
                if below(doc, middle) == Some(true) {
                    high = middle;
                } else {
                    low = middle;
                }
            }
            return Some(high);
        }
        previous = t;
        t += step;
    }
    None
}

/// Gives streamed copies of edited terrains in a world their edited tiles (after spawning).
pub(crate) fn override_edited_tiles(
    terrains: &HashMap<PathBuf, TerrainDocument>,
    asset_root: &Path,
    world: &mut World,
) {
    for (asset, doc) in terrains {
        if doc.edited.is_empty() {
            continue;
        }
        let full = asset_root.join(asset);
        let entities: Vec<Entity> = world
            .query_ref::<(Entity, &Terrain, &TerrainStream)>()
            .filter(|(_, terrain, _)| terrain.asset == full)
            .map(|(entity, _, _)| entity)
            .collect();
        for entity in entities {
            let Some(stream) = world.get_mut::<TerrainStream>(entity) else {
                continue;
            };
            for &(x, z) in &doc.edited {
                if let Some(tile) = doc.tiles.get(&(x, z)) {
                    stream.0.set_tile_override(x, z, Arc::new(tile.clone()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brush_weights_fall_off_past_their_hardness() {
        let brush = Brush {
            radius: 10.0,
            hardness: 0.5,
            ..Default::default()
        };
        assert_eq!(brush.weight(0.0), 1.0);
        assert_eq!(brush.weight(5.0), 1.0);
        assert!((brush.weight(7.5) - 0.5).abs() < 1e-5);
        assert_eq!(brush.weight(10.0), 0.0);
        assert_eq!(brush.weight(12.0), 0.0);
        let soft = Brush {
            hardness: 0.0,
            ..brush
        };
        assert!(soft.weight(1.0) < 1.0 && soft.weight(1.0) > soft.weight(2.0));
    }

    #[test]
    fn shared_vertices_belong_to_both_tiles() {
        assert_eq!(containing(0, 3), [(0, 0)]);
        assert_eq!(containing(255, 3), [(0, 255)]);
        assert_eq!(containing(256, 3), [(1, 0), (0, 256)]);
        assert_eq!(containing(768, 3), [(2, 256)]);
        assert_eq!(primary(768, 3), (2, 256));
    }

    #[test]
    fn patches_round_trip_a_rectangle_and_trees() {
        let mut tile = TileData::flat(100);
        let rect = TileRect::from_corners(250, 3, 256, 9).unwrap();
        let mut edited = tile.clone();
        edited.set_height(256, 9, 4000);
        edited.set_splat(250, 3, [0, 0, 255, 0, 0, 0, 0, 0]);
        edited.set_hole(255, 8, true);
        edited.set_density(252, 5, 77);
        edited.set_trees(vec![TreeInstance {
            column: 253.5,
            row: 4.25,
            yaw: 1.0,
            scale: 1.1,
            layer: 2,
        }]);
        let patch = TerrainPatchData::capture(&edited, rect, true);
        assert!(patch.compressed_len() < 200, "{}", patch.compressed_len());
        patch.restore(&mut tile, rect).unwrap();
        assert_eq!(tile, edited);
        // Without trees, the trees stay as they are.
        let flat = TerrainPatchData::capture(&TileData::flat(100), rect, false);
        flat.restore(&mut tile, rect).unwrap();
        assert_eq!(tile.height(256, 9), 100);
        assert_eq!(tile.trees().len(), 1);
        assert!(flat.restore(&mut tile, TileRect::FULL).is_err());
    }

    #[test]
    fn noise_is_smooth_bounded_and_seeded() {
        let a = value_noise(3.25, 7.5, 1);
        assert_eq!(a, value_noise(3.25, 7.5, 1));
        assert_ne!(a, value_noise(3.25, 7.5, 2));
        for i in 0..1000 {
            let x = i as f32 * 0.137;
            let n = value_noise(x, x * 0.61, 9);
            assert!((-1.0..=1.0).contains(&n));
            assert!((n - value_noise(x + 0.001, x * 0.61, 9)).abs() < 0.01);
        }
    }
}
