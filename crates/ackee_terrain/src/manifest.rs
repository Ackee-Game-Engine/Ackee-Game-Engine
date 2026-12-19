//! The `*.terrain.ron` manifest: the tile grid, the splat layers and each tile's content hash.
//!
//! ```ron
//! (
//!     version: 1,
//!     tiles: (2, 2),
//!     layers: [
//!         (name: "grass", size: 3.0, albedo_texture: Some("textures/grass.png")),
//!         (name: "rock", albedo: (0.4, 0.38, 0.35)),
//!     ],
//!     hashes: [
//!         "8f3a0c1d2e4b5a69",
//!         ...
//!     ],
//! )
//! ```
//!
//! Tiles live beside the manifest in a directory named after it: `island.terrain.ron` keeps
//! tile `(x, z)` in `island_tiles/<x>_<z>.tile`. `hashes` lists every tile's
//! [`ackee_vfs::content_hash`] row by row (`z`, then `x`), so the manifest's own hash covers
//! the whole terrain and matches the pack entries the tiles are cooked into.
//!
//! Layer textures are named relative to the asset directory, like material textures. Fields
//! left at their defaults are not written.
//!
//! **Larger tiles (Phase 55b).** `tile_cells: 1024` stores the terrain in tiles of 1024 cells
//! a side (512 and 2048 too; 256, today's, is left unwritten). The file's `tiles`, `sparse` and
//! `hashes` count those stored tiles; once parsed the manifest counts the 256-cell *pages* they
//! are cut into, which is what everything that streams, draws, collides and edits sees, so a
//! large-tile terrain behaves exactly as the terrain of 256-cell tiles it is. Every page of a
//! stored tile carries its file's hash.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::TerrainError;
use crate::foliage::GrassLayer;
use crate::tile::{CELL_RESOLUTION, MAX_LAYERS, TILE_CELL_SIZES};

/// The manifest format version this build reads and writes.
pub const MANIFEST_VERSION: u32 = 1;
/// Tiles along each side of a terrain whose every tile is present, at most.
pub const MAX_TILES: u32 = 64;
/// Tiles along each side of a sparse terrain (Phase 55b), at most: one of 4096 × 4096 tiles of
/// 250 m is a world a thousand kilometres across.
pub const MAX_SPARSE_TILES: u32 = 4096;
/// Tiles a sparse terrain lists, at most (counted in 256-cell pages: a terrain of 1024-cell
/// tiles lists at most 4096 of them).
pub const MAX_PRESENT_TILES: usize = 1 << 16;
/// The manifest file suffix.
pub const MANIFEST_SUFFIX: &str = ".terrain.ron";
/// The tile file extension.
pub const TILE_EXTENSION: &str = "tile";

/// A terrain manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainManifest {
    pub version: u32,
    /// Tiles along X and along Z: in the file, stored tiles; parsed, 256-cell pages (see the
    /// module docs).
    pub tiles: (u32, u32),
    /// Cells along each side of a stored tile (Phase 55b): one of 256 (the default),
    /// 512, 1024 and 2048.
    #[serde(default = "page_cells")]
    pub tile_cells: u32,
    /// The tiles that are there, row by row (`z`, then `x`), for a terrain too large to have
    /// them all (Phase 55b): a sparse region table, as Godot's Terrain3D has. Empty for a
    /// terrain whose every tile is present, which is every terrain before it.
    #[serde(default)]
    pub sparse: Vec<(u32, u32)>,
    /// How far (in layer heights, 0 to 1) a layer's height map reaches into its neighbours
    /// where they blend: small values give sharp, height-shaped transitions.
    #[serde(default = "default_height_blend")]
    pub height_blend: f32,
    /// How strongly low-frequency noise varies the layers' brightness across the terrain
    /// (0 to 1), to hide texture tiling from afar.
    #[serde(default = "default_macro_variation")]
    pub macro_variation: f32,
    /// How many times larger the layers' textures are laid in the distance, so that they do not
    /// repeat every few metres to the horizon: 0, the default, lays them the same everywhere.
    #[serde(default)]
    pub far_scale: f32,
    /// How strongly the ground mirrors light, as a share of a smooth dielectric's (0 to 1): 1, the
    /// default, suits stone; grass and loose soil want a third or less, or a low sun bleaches them.
    #[serde(default = "one")]
    pub specular: f32,
    /// A picture laid over the whole terrain, its top left in the (-X, -Z) corner, whose values
    /// are taken as they are stored (linear): rgb multiplies the layers' colour, one half
    /// leaving it alone, and alpha is how much of the sky the ground there sees. Grass and trees
    /// take the colour under them by their layer's `leaf.ground`.
    #[serde(default)]
    pub ground_map: Option<String>,
    /// Splat layers, in weight-channel order (up to eight).
    pub layers: Vec<TerrainLayer>,
    /// Grass scattered over the foliage density map (see [`crate::foliage`]).
    #[serde(default)]
    pub grass: Vec<GrassLayer>,
    /// The `*.foliage.ron` files painted trees use, by their tiles' tree layer index.
    #[serde(default)]
    pub trees: Vec<String>,
    /// The layers the tiles are evaluated from (Phase 51a), bottom first. Empty for a terrain
    /// that is just its tiles.
    #[serde(default)]
    pub stack: Vec<crate::stack::StackLayer>,
    /// The biomes of the terrain's biome map (Phase 51e), by index; empty without one.
    #[serde(default)]
    pub biomes: Vec<String>,
    /// Each present tile's content hash, row by row.
    #[serde(with = "hex_hashes")]
    pub hashes: Vec<u64>,
}

/// A splat layer: how the ground looks where it is painted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerrainLayer {
    /// Unique within the terrain; gameplay code tells surfaces apart by it (footsteps).
    pub name: String,
    /// Linear RGB, multiplying the albedo texture (or the layer's colour without one).
    #[serde(default = "default_albedo")]
    pub albedo: [f32; 3],
    /// Multiplies the roughness in the ORM texture's green channel.
    #[serde(default = "one")]
    pub roughness: f32,
    /// Scales the normal map's tilt.
    #[serde(default = "one")]
    pub normal_scale: f32,
    /// Meters one texture repeat covers.
    #[serde(default = "default_size")]
    pub size: f32,
    /// sRGB albedo; its alpha is the height layers blend by (opaque where there is none).
    #[serde(default)]
    pub albedo_texture: Option<String>,
    /// Tangent-space normal map (green points up the image, as in glTF).
    #[serde(default)]
    pub normal_texture: Option<String>,
    /// Occlusion (red), roughness (green) and metallic (blue).
    #[serde(default)]
    pub orm_texture: Option<String>,
    /// A global material parameter whose rgb multiplies this layer's albedo, so one value can
    /// darken the ground along with everything else that names it.
    #[serde(default)]
    pub albedo_parameter: Option<String>,
    /// A global material parameter whose x multiplies this layer's roughness -- which is what
    /// a `wetness` parameter reaches for first.
    #[serde(default)]
    pub roughness_parameter: Option<String>,
}

fn default_albedo() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

fn one() -> f32 {
    1.0
}

fn default_size() -> f32 {
    4.0
}

fn default_height_blend() -> f32 {
    0.2
}

fn default_macro_variation() -> f32 {
    0.25
}

fn page_cells() -> u32 {
    CELL_RESOLUTION
}

impl TerrainLayer {
    /// A white, untextured layer.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            albedo: default_albedo(),
            roughness: one(),
            normal_scale: one(),
            size: default_size(),
            albedo_texture: None,
            normal_texture: None,
            orm_texture: None,
            albedo_parameter: None,
            roughness_parameter: None,
        }
    }

    /// The layer with another albedo.
    pub fn with_albedo(self, albedo: [f32; 3]) -> Self {
        Self { albedo, ..self }
    }

    /// The layer with textures (albedo, normal, ORM), named relative to the asset directory.
    pub fn with_textures(
        self,
        albedo: Option<&str>,
        normal: Option<&str>,
        orm: Option<&str>,
    ) -> Self {
        Self {
            albedo_texture: albedo.map(str::to_owned),
            normal_texture: normal.map(str::to_owned),
            orm_texture: orm.map(str::to_owned),
            ..self
        }
    }

    /// The texture the layer names for each kind, in [`TextureKind::ALL`] order.
    pub fn texture_files(&self) -> [Option<&str>; 3] {
        [
            self.albedo_texture.as_deref(),
            self.normal_texture.as_deref(),
            self.orm_texture.as_deref(),
        ]
    }
}

/// The kinds of texture a layer can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureKind {
    Albedo,
    Normal,
    Orm,
}

impl TextureKind {
    pub const ALL: [Self; 3] = [Self::Albedo, Self::Normal, Self::Orm];

    pub fn label(self) -> &'static str {
        match self {
            Self::Albedo => "albedo",
            Self::Normal => "normal",
            Self::Orm => "ORM",
        }
    }
}

#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

impl TerrainManifest {
    /// A manifest for a grid of tiles whose hashes are not known yet (zero).
    pub fn new(tiles: (u32, u32), layers: Vec<TerrainLayer>) -> Self {
        Self {
            version: MANIFEST_VERSION,
            tiles,
            tile_cells: page_cells(),
            sparse: Vec::new(),
            height_blend: default_height_blend(),
            macro_variation: default_macro_variation(),
            far_scale: 0.0,
            specular: one(),
            ground_map: None,
            grass: Vec::new(),
            trees: Vec::new(),
            stack: Vec::new(),
            biomes: Vec::new(),
            layers,
            hashes: vec![0; (tiles.0 * tiles.1) as usize],
        }
    }

    /// Reads and validates a manifest.
    pub fn load(path: &Path) -> Result<Self, TerrainError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| TerrainError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    /// Parses and validates manifest text. `path` is only used in errors.
    pub fn parse(text: &str, path: &Path) -> Result<Self, TerrainError> {
        let parse_error = |e: ron::error::SpannedError| TerrainError::Parse {
            path: path.into(),
            message: e.to_string(),
        };
        // The version first, so a newer file is refused by its version rather than by a field
        // this build doesn't know.
        let VersionOnly { version } = ron::from_str(text).map_err(parse_error)?;
        if version != MANIFEST_VERSION {
            return Err(TerrainError::Invalid {
                path: path.into(),
                message: format!(
                    "terrain manifest version {version} is not supported (expected {MANIFEST_VERSION})"
                ),
            });
        }
        let manifest: Self = ron::from_str(text).map_err(parse_error)?;
        let invalid = |message| TerrainError::Invalid {
            path: path.into(),
            message,
        };
        if !TILE_CELL_SIZES.contains(&manifest.tile_cells) {
            return Err(invalid(format!(
                "tile_cells is one of {TILE_CELL_SIZES:?}, not {}",
                manifest.tile_cells
            )));
        }
        let manifest = manifest.into_pages().map_err(invalid)?;
        manifest.validate().map_err(invalid)?;
        Ok(manifest)
    }

    /// Pages of 256 cells along each side of a stored tile: 1, 2, 4 or 8.
    pub fn pages_per_tile(&self) -> u32 {
        (self.tile_cells / CELL_RESOLUTION).max(1)
    }

    /// The manifest of stored tiles of `cells` cells (Phase 55b), its pages as they are: the
    /// grid must be whole stored tiles, and a sparse one list every page of each.
    pub fn with_tile_cells(mut self, cells: u32) -> Self {
        assert!(
            TILE_CELL_SIZES.contains(&cells),
            "{cells} is not a tile size"
        );
        self.tile_cells = cells;
        self
    }

    /// The stored tile a page is in, and where in it: `((x, z), (column, row))` in pages.
    pub fn stored_tile_of(&self, x: u32, z: u32) -> ((u32, u32), (u32, u32)) {
        let k = self.pages_per_tile();
        ((x / k, z / k), (x % k, z % k))
    }

    /// The stored tiles along X and Z: the file's grid.
    pub fn stored_tiles(&self) -> (u32, u32) {
        let k = self.pages_per_tile();
        (self.tiles.0.div_ceil(k), self.tiles.1.div_ceil(k))
    }

    /// Every stored tile that is there, row by row: the tile files.
    pub fn stored_coords(&self) -> Vec<(u32, u32)> {
        let k = self.pages_per_tile();
        if k == 1 {
            return self.tile_coords().collect();
        }
        let mut stored: Vec<(u32, u32)> = self.tile_coords().map(|(x, z)| (x / k, z / k)).collect();
        stored.sort_unstable_by_key(|&(x, z)| (z, x));
        stored.dedup();
        stored
    }

    /// The pages of stored tile `(x, z)`, row by row.
    pub fn pages_of(&self, x: u32, z: u32) -> Vec<(u32, u32)> {
        let k = self.pages_per_tile();
        (0..k)
            .flat_map(|pz| (0..k).map(move |px| (x * k + px, z * k + pz)))
            .collect()
    }

    /// The content hash recorded for stored tile `(x, z)`'s file.
    pub fn stored_hash(&self, x: u32, z: u32) -> Option<u64> {
        let k = self.pages_per_tile();
        self.try_tile_index(x * k, z * k).map(|i| self.hashes[i])
    }

    /// The file's stored tiles cut into pages: the grid, the sparse list and the hashes (each
    /// page its file's). Nothing changes for 256-cell tiles.
    fn into_pages(mut self) -> Result<Self, String> {
        let k = self.pages_per_tile();
        if k == 1 {
            return Ok(self);
        }
        let stored = self.tiles;
        let (sx, sz) = stored;
        let limit = if self.is_sparse() {
            MAX_SPARSE_TILES
        } else {
            MAX_TILES
        };
        if !(1..=limit).contains(&sx) || !(1..=limit).contains(&sz) {
            return Err(format!(
                "a terrain has 1 to {limit} stored tiles along each side, not {sx} × {sz}"
            ));
        }
        let count = if self.is_sparse() {
            self.sparse.len()
        } else {
            (sx * sz) as usize
        };
        if self.hashes.len() != count {
            return Err(format!(
                "{} tile hashes are listed, but {count} stored tiles need {count}",
                self.hashes.len()
            ));
        }
        if count * (k * k) as usize > MAX_PRESENT_TILES && self.is_sparse() {
            return Err(format!(
                "a sparse terrain holds at most {MAX_PRESENT_TILES} pages of 256 cells, not {}",
                count * (k * k) as usize
            ));
        }
        self.tiles = (sx * k, sz * k);
        if self.is_sparse() {
            let mut pages: Vec<((u32, u32), u64)> = Vec::with_capacity(count * (k * k) as usize);
            for (&(x, z), &hash) in self.sparse.iter().zip(&self.hashes) {
                for pz in 0..k {
                    for px in 0..k {
                        pages.push(((x * k + px, z * k + pz), hash));
                    }
                }
            }
            pages.sort_unstable_by_key(|&((x, z), _)| (z, x));
            self.sparse = pages.iter().map(|&(tile, _)| tile).collect();
            self.hashes = pages.into_iter().map(|(_, hash)| hash).collect();
        } else {
            let hashes = std::mem::take(&mut self.hashes);
            self.hashes = (0..sz * k)
                .flat_map(|z| (0..sx * k).map(move |x| (x, z)))
                .map(|(x, z)| hashes[((z / k) * sx + x / k) as usize])
                .collect();
        }
        Ok(self)
    }

    /// A manifest for a sparse grid with only `present` tiles (row by row), hashes zero.
    pub fn sparse(tiles: (u32, u32), present: Vec<(u32, u32)>, layers: Vec<TerrainLayer>) -> Self {
        let mut present = present;
        present.sort_unstable_by_key(|&(x, z)| (z, x));
        present.dedup();
        Self {
            hashes: vec![0; present.len()],
            sparse: present,
            ..Self::new((1, 1), layers)
        }
        .with_tiles(tiles)
    }

    fn with_tiles(mut self, tiles: (u32, u32)) -> Self {
        self.tiles = tiles;
        self
    }

    /// Whether only some tiles are present.
    pub fn is_sparse(&self) -> bool {
        !self.sparse.is_empty()
    }

    /// Checks the grid size, the layers and the hash count.
    pub fn validate(&self) -> Result<(), String> {
        if !TILE_CELL_SIZES.contains(&self.tile_cells) {
            return Err(format!(
                "tile_cells is one of {TILE_CELL_SIZES:?}, not {}",
                self.tile_cells
            ));
        }
        let k = self.pages_per_tile();
        if k > 1 {
            // The limits are on the files; the pages are whole stored tiles.
            if !self.tiles.0.is_multiple_of(k) || !self.tiles.1.is_multiple_of(k) {
                return Err(format!(
                    "a terrain of {}-cell tiles has whole tiles of {k} × {k} pages, not {} × {} pages",
                    self.tile_cells, self.tiles.0, self.tiles.1
                ));
            }
            let stored = self.stored_coords();
            if self.is_sparse() && stored.len() * (k * k) as usize != self.sparse.len() {
                return Err(format!(
                    "a sparse terrain of {}-cell tiles lists every page of each tile",
                    self.tile_cells
                ));
            }
        }
        let (x, z) = self.stored_tiles();
        if self.is_sparse() {
            if !(1..=MAX_SPARSE_TILES).contains(&x) || !(1..=MAX_SPARSE_TILES).contains(&z) {
                return Err(format!(
                    "a sparse terrain has 1 to {MAX_SPARSE_TILES} tiles along each side, not {x} × {z}"
                ));
            }
            if self.sparse.len() > MAX_PRESENT_TILES {
                return Err(format!(
                    "a sparse terrain lists at most {MAX_PRESENT_TILES} tiles, not {}",
                    self.sparse.len()
                ));
            }
            for pair in self.sparse.windows(2) {
                let ((ax, az), (bx, bz)) = (pair[0], pair[1]);
                if (az, ax) >= (bz, bx) {
                    return Err(format!(
                        "the sparse tiles are listed once each, row by row: ({bx}, {bz}) follows ({ax}, {az})"
                    ));
                }
            }
            if let Some((tx, tz)) = self
                .sparse
                .iter()
                .find(|(tx, tz)| *tx >= self.tiles.0 || *tz >= self.tiles.1)
            {
                return Err(format!(
                    "the sparse tile ({tx}, {tz}) is outside the {} × {} grid",
                    self.tiles.0, self.tiles.1
                ));
            }
        } else if !(1..=MAX_TILES).contains(&x) || !(1..=MAX_TILES).contains(&z) {
            return Err(format!(
                "a terrain has 1 to {MAX_TILES} tiles along each side, not {x} × {z} \
                 (a larger one lists the tiles it has: `sparse`)"
            ));
        }
        if self.layers.is_empty() || self.layers.len() > MAX_LAYERS {
            return Err(format!(
                "a terrain has 1 to {MAX_LAYERS} layers, not {}",
                self.layers.len()
            ));
        }
        if !(self.height_blend > 0.0 && self.height_blend <= 1.0) {
            return Err(format!(
                "height_blend is above 0 and at most 1, not {}",
                self.height_blend
            ));
        }
        if !(0.0..=1.0).contains(&self.specular) {
            return Err(format!(
                "specular is between 0 and 1, not {}",
                self.specular
            ));
        }
        if !(0.0..=64.0).contains(&self.far_scale) {
            return Err(format!(
                "far_scale is between 0 and 64, not {}",
                self.far_scale
            ));
        }
        if !(0.0..=1.0).contains(&self.macro_variation) {
            return Err(format!(
                "macro_variation is between 0 and 1, not {}",
                self.macro_variation
            ));
        }
        for (i, layer) in self.layers.iter().enumerate() {
            if layer.name.trim().is_empty() {
                return Err(format!("layer {i} has no name"));
            }
            if self.layers[..i].iter().any(|l| l.name == layer.name) {
                return Err(format!("two layers are named `{}`", layer.name));
            }
            let name = &layer.name;
            if !(layer.size.is_finite() && layer.size > 0.0) {
                return Err(format!(
                    "layer `{name}` has size {}; textures need a positive size in meters",
                    layer.size
                ));
            }
            if layer.albedo.iter().any(|c| !(0.0..=1.0).contains(c))
                || !(0.0..=1.0).contains(&layer.roughness)
                || !(layer.normal_scale.is_finite() && layer.normal_scale >= 0.0)
            {
                return Err(format!(
                    "layer `{name}`: albedo and roughness are between 0 and 1, and normal_scale is not negative"
                ));
            }
            for (kind, file) in TextureKind::ALL.into_iter().zip(layer.texture_files()) {
                if file.is_some_and(|file| file.trim().is_empty()) {
                    return Err(format!(
                        "layer `{name}` names an empty {} texture",
                        kind.label()
                    ));
                }
            }
        }
        for (i, grass) in self.grass.iter().enumerate() {
            if grass.foliage.trim().is_empty() {
                return Err(format!("grass layer {i} names no foliage"));
            }
            if let Some(layer) = &grass.layer
                && self.layer_index(layer).is_none()
            {
                return Err(format!(
                    "grass layer {i} grows on splat layer `{layer}`, which the terrain doesn't have"
                ));
            }
        }
        if self.trees.len() > 256 {
            return Err(format!(
                "a terrain has at most 256 tree layers, not {}",
                self.trees.len()
            ));
        }
        if let Some(i) = self.trees.iter().position(|t| t.trim().is_empty()) {
            return Err(format!("tree layer {i} names no foliage"));
        }
        let expected = self.tile_count();
        if self.hashes.len() != expected {
            let tiles = if self.is_sparse() {
                format!("the {expected} sparse tiles")
            } else {
                format!("{} × {} tiles", self.tiles.0, self.tiles.1)
            };
            return Err(format!(
                "{} tile hashes are listed, but {tiles} need {expected}",
                self.hashes.len()
            ));
        }
        Ok(())
    }

    /// How many tiles the terrain has.
    pub fn tile_count(&self) -> usize {
        if self.is_sparse() {
            self.sparse.len()
        } else {
            (self.tiles.0 * self.tiles.1) as usize
        }
    }

    /// Whether tile `(x, z)` is there.
    pub fn has_tile(&self, x: u32, z: u32) -> bool {
        self.try_tile_index(x, z).is_some()
    }

    /// The index of tile `(x, z)` in [`hashes`](Self::hashes), if it is there.
    pub fn try_tile_index(&self, x: u32, z: u32) -> Option<usize> {
        if x >= self.tiles.0 || z >= self.tiles.1 {
            return None;
        }
        if self.is_sparse() {
            self.sparse
                .binary_search_by_key(&(z, x), |&(tx, tz)| (tz, tx))
                .ok()
        } else {
            Some((z * self.tiles.0 + x) as usize)
        }
    }

    /// The index of tile `(x, z)` in [`hashes`](Self::hashes).
    pub fn tile_index(&self, x: u32, z: u32) -> usize {
        self.try_tile_index(x, z).unwrap_or_else(|| {
            panic!(
                "tile ({x}, {z}) is not one of the {} × {} terrain's",
                self.tiles.0, self.tiles.1
            )
        })
    }

    /// Every tile coordinate that is there, row by row.
    pub fn tile_coords(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (width, depth) = self.tiles;
        let sparse = self.sparse.clone();
        let dense = sparse
            .is_empty()
            .then(move || (0..depth).flat_map(move |z| (0..width).map(move |x| (x, z))));
        dense.into_iter().flatten().chain(sparse)
    }

    /// The index of a layer by name.
    pub fn layer_index(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|l| l.name == name)
    }

    /// The manifest text in its canonical layout: one layer and one hash per line, `\n` line
    /// ends. Saving the same terrain twice gives the same bytes.
    pub fn to_ron(&self) -> String {
        let k = self.pages_per_tile();
        // The file counts stored tiles: each one's first page stands for it.
        let stored = self.stored_coords();
        let (sparse, hashes): (Vec<(u32, u32)>, Vec<u64>) = if k == 1 {
            (self.sparse.clone(), self.hashes.clone())
        } else {
            let hashes = stored
                .iter()
                .map(|&(x, z)| self.stored_hash(x, z).unwrap_or(0))
                .collect();
            (if self.is_sparse() { stored } else { Vec::new() }, hashes)
        };
        let mut out = String::new();
        out.push_str("(\n");
        out.push_str(&format!("    version: {},\n", self.version));
        let (tiles_x, tiles_z) = self.stored_tiles();
        out.push_str(&format!("    tiles: ({tiles_x}, {tiles_z}),\n"));
        if k > 1 {
            out.push_str(&format!("    tile_cells: {},\n", self.tile_cells));
        }
        if !sparse.is_empty() {
            out.push_str("    sparse: [\n");
            for row in sparse.chunks(8) {
                let pairs: Vec<String> = row.iter().map(|(x, z)| format!("({x}, {z})")).collect();
                out.push_str(&format!("        {},\n", pairs.join(", ")));
            }
            out.push_str("    ],\n");
        }
        if self.height_blend != default_height_blend() {
            out.push_str(&format!(
                "    height_blend: {},\n",
                ron_text(&self.height_blend)
            ));
        }
        if self.macro_variation != default_macro_variation() {
            out.push_str(&format!(
                "    macro_variation: {},\n",
                ron_text(&self.macro_variation)
            ));
        }
        if self.far_scale != 0.0 {
            out.push_str(&format!("    far_scale: {},\n", ron_text(&self.far_scale)));
        }
        if self.specular != one() {
            out.push_str(&format!("    specular: {},\n", ron_text(&self.specular)));
        }
        if let Some(map) = &self.ground_map {
            out.push_str(&format!("    ground_map: Some({}),\n", ron_text(map)));
        }
        out.push_str("    layers: [\n");
        for layer in &self.layers {
            let mut fields = format!("name: {}", ron_text(&layer.name));
            if layer.albedo != default_albedo() {
                let [r, g, b] = layer.albedo.map(|c| ron_text(&c));
                fields.push_str(&format!(", albedo: ({r}, {g}, {b})"));
            }
            for (field, value, default) in [
                ("roughness", layer.roughness, one()),
                ("normal_scale", layer.normal_scale, one()),
                ("size", layer.size, default_size()),
            ] {
                if value != default {
                    fields.push_str(&format!(", {field}: {}", ron_text(&value)));
                }
            }
            for (field, file) in [
                ("albedo_texture", &layer.albedo_texture),
                ("normal_texture", &layer.normal_texture),
                ("orm_texture", &layer.orm_texture),
            ] {
                if let Some(file) = file {
                    fields.push_str(&format!(", {field}: Some({})", ron_text(file)));
                }
            }
            out.push_str(&format!("        ({fields}),\n"));
        }
        out.push_str("    ],\n");
        if !self.grass.is_empty() {
            out.push_str("    grass: [\n");
            for grass in &self.grass {
                let mut fields = format!("foliage: {}", ron_text(&grass.foliage));
                if let Some(layer) = &grass.layer {
                    fields.push_str(&format!(", layer: Some({})", ron_text(layer)));
                }
                out.push_str(&format!("        ({fields}),\n"));
            }
            out.push_str("    ],\n");
        }
        if !self.trees.is_empty() {
            out.push_str("    trees: [\n");
            for tree in &self.trees {
                out.push_str(&format!("        {},\n", ron_text(tree)));
            }
            out.push_str("    ],\n");
        }
        if !self.biomes.is_empty() {
            let names: Vec<String> = self.biomes.iter().map(ron_text).collect();
            out.push_str(&format!("    biomes: [{}],\n", names.join(", ")));
        }
        if !self.stack.is_empty() {
            out.push_str("    stack: [\n");
            for layer in &self.stack {
                out.push_str(&format!("        {},\n", layer.to_ron()));
            }
            out.push_str("    ],\n");
        }
        out.push_str("    hashes: [\n");
        for hash in &hashes {
            out.push_str(&format!("        \"{hash:016x}\",\n"));
        }
        out.push_str("    ],\n");
        out.push_str(")\n");
        out
    }

    /// A hash of the whole terrain: its grid, layers and every tile's content. Two terrains
    /// with the same hash have the same data.
    pub fn content_hash(&self) -> u64 {
        ackee_vfs::content_hash(self.to_ron().as_bytes())
    }
}

/// The file of tile `(x, z)` of the terrain whose manifest is at `manifest`.
pub fn tile_path(manifest: &Path, x: u32, z: u32) -> PathBuf {
    tile_dir(manifest).join(format!("{x}_{z}.{TILE_EXTENSION}"))
}

/// The directory holding a terrain's tiles: `<name>_tiles` beside `<name>.terrain.ron`.
pub fn tile_dir(manifest: &Path) -> PathBuf {
    let file = manifest
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = file
        .strip_suffix(MANIFEST_SUFFIX)
        .or_else(|| file.strip_suffix(".ron"))
        .unwrap_or(&file);
    manifest.with_file_name(format!("{stem}_tiles"))
}

fn ron_text<T: Serialize>(value: &T) -> String {
    ron::to_string(value).expect("terrain manifest values always serialize")
}

mod hex_hashes {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(hashes: &[u64], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(hashes.iter().map(|h| format!("{h:016x}")))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u64>, D::Error> {
        Vec::<String>::deserialize(deserializer)?
            .iter()
            .map(|text| {
                if text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
                    u64::from_str_radix(text, 16).map_err(D::Error::custom)
                } else {
                    Err(D::Error::custom(format!(
                        "`{text}` is not a tile hash (16 hexadecimal digits)"
                    )))
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> TerrainManifest {
        let mut manifest = TerrainManifest::new(
            (2, 1),
            vec![
                TerrainLayer::new("grass"),
                TerrainLayer::new("rock \"cliff\""),
            ],
        );
        manifest.hashes = vec![0x0123_4567_89ab_cdef, u64::MAX];
        manifest
    }

    #[test]
    fn a_sparse_terrain_lists_its_tiles_and_round_trips() {
        let mut manifest = TerrainManifest::sparse(
            (4096, 4096),
            vec![(4095, 4095), (0, 0), (17, 3), (2, 3)],
            vec![TerrainLayer::new("ground")],
        );
        manifest.hashes = vec![1, 2, 3, 4];
        manifest.validate().unwrap();
        assert_eq!(manifest.tile_count(), 4);
        assert_eq!(
            manifest.tile_coords().collect::<Vec<_>>(),
            [(0, 0), (2, 3), (17, 3), (4095, 4095)],
            "row by row"
        );
        assert_eq!(manifest.tile_index(17, 3), 2);
        assert!(manifest.has_tile(4095, 4095));
        assert!(!manifest.has_tile(1, 0), "an absent tile");
        assert!(!manifest.has_tile(4096, 0), "outside the grid");
        let text = manifest.to_ron();
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
        assert_eq!(back.to_ron(), text);

        // Listed out of order, twice, or outside the grid: refused.
        let mut bad = manifest.clone();
        bad.sparse.swap(0, 1);
        assert!(bad.validate().unwrap_err().contains("row by row"));
        let mut bad = manifest.clone();
        bad.sparse[3] = (4096, 4095);
        assert!(bad.validate().unwrap_err().contains("outside"));
        // A dense terrain past 64 tiles is told how to be larger.
        let dense = TerrainManifest::new((65, 1), vec![TerrainLayer::new("ground")]);
        assert!(dense.validate().unwrap_err().contains("sparse"));
    }

    /// Phase 55b: a manifest of 512-cell tiles is written in stored tiles and read in pages.
    #[test]
    fn a_large_tile_manifest_is_written_in_tiles_and_read_in_pages() {
        let mut manifest =
            TerrainManifest::new((4, 2), vec![TerrainLayer::new("ground")]).with_tile_cells(512);
        manifest.validate().unwrap();
        assert_eq!(manifest.pages_per_tile(), 2);
        assert_eq!(manifest.stored_tiles(), (2, 1));
        assert_eq!(manifest.stored_coords(), [(0, 0), (1, 0)]);
        assert_eq!(manifest.stored_tile_of(3, 1), ((1, 0), (1, 1)));
        assert_eq!(manifest.pages_of(1, 0), [(2, 0), (3, 0), (2, 1), (3, 1)]);
        // Each page carries its file's hash.
        for (x, z) in manifest.tile_coords() {
            let index = manifest.tile_index(x, z);
            manifest.hashes[index] = if x < 2 { 0xaaaa } else { 0xbbbb };
        }
        let text = manifest.to_ron();
        assert!(
            text.contains("    tiles: (2, 1),\n    tile_cells: 512,\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "hashes: [\n        \"000000000000aaaa\",\n        \"000000000000bbbb\",\n    ],"
            ),
            "{text}"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
        assert_eq!(back.to_ron(), text);
        assert_eq!(back.stored_hash(1, 0), Some(0xbbbb));

        // Sparse: each listed tile is all its pages.
        let mut sparse = TerrainManifest::sparse(
            (8192, 8192),
            vec![(4096, 4096), (4097, 4096), (4096, 4097), (4097, 4097)],
            vec![TerrainLayer::new("ground")],
        )
        .with_tile_cells(512);
        sparse.hashes = vec![7; 4];
        sparse.validate().unwrap();
        let text = sparse.to_ron();
        assert!(text.contains("tiles: (4096, 4096),"), "{text}");
        assert!(
            text.contains("sparse: [\n        (2048, 2048),\n    ],"),
            "{text}"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, sparse);
        assert!(back.has_tile(4097, 4097) && !back.has_tile(4098, 4096));

        // A grid that is not whole tiles, a size that is not one, a sparse list missing a page.
        let path = Path::new("bad.terrain.ron");
        assert!(
            TerrainManifest::new((3, 2), vec![TerrainLayer::new("a")])
                .with_tile_cells(512)
                .validate()
                .unwrap_err()
                .contains("whole tiles")
        );
        let error = TerrainManifest::parse(
            "(version: 1, tiles: (1, 1), tile_cells: 300, layers: [(name: \"a\")], hashes: [\"0000000000000000\"])",
            path,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("not 300"), "{error}");
        let mut holed = sparse.clone();
        holed.sparse.remove(1);
        holed.hashes.remove(1);
        assert!(holed.validate().unwrap_err().contains("every page"));
        // Today's manifests say nothing new.
        assert!(!self::manifest().to_ron().contains("tile_cells"));
    }

    #[test]
    fn canonical_text_round_trips() {
        let manifest = manifest();
        let text = manifest.to_ron();
        assert_eq!(
            text,
            "(\n    version: 1,\n    tiles: (2, 1),\n    layers: [\n        (name: \"grass\"),\n        (name: \"rock \\\"cliff\\\"\"),\n    ],\n    hashes: [\n        \"0123456789abcdef\",\n        \"ffffffffffffffff\",\n    ],\n)\n"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
        assert_eq!(back.to_ron(), text);

        // Looks are written only when they aren't the defaults.
        let mut manifest = manifest;
        manifest.height_blend = 0.5;
        manifest.macro_variation = 0.0;
        manifest.far_scale = 5.0;
        manifest.specular = 0.25;
        manifest.ground_map = Some("terrain/ground.png".into());
        manifest.layers[0] = TerrainLayer::new("grass")
            .with_albedo([0.25, 0.5, 0.125])
            .with_textures(
                Some("textures/grass.png"),
                None,
                Some("textures/grass_orm.png"),
            );
        manifest.layers[1].roughness = 0.5;
        manifest.layers[1].normal_scale = 2.0;
        manifest.layers[1].size = 8.5;
        let text = manifest.to_ron();
        assert!(
            text.contains("    height_blend: 0.5,\n    macro_variation: 0.0,\n    far_scale: 5.0,\n    specular: 0.25,\n    ground_map: Some(\"terrain/ground.png\"),\n    layers: [\n"),
            "{text}"
        );
        assert!(
            text.contains("(name: \"grass\", albedo: (0.25, 0.5, 0.125), albedo_texture: Some(\"textures/grass.png\"), orm_texture: Some(\"textures/grass_orm.png\")),\n"),
            "{text}"
        );
        assert!(
            text.contains("\\\"cliff\\\"\", roughness: 0.5, normal_scale: 2.0, size: 8.5),\n"),
            "{text}"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
        assert_eq!(back.to_ron(), text);

        // Foliage lists come after the layers, when there are any.
        manifest.grass = vec![
            GrassLayer {
                foliage: "foliage/grass.foliage.ron".into(),
                layer: Some("grass".into()),
            },
            GrassLayer {
                foliage: "foliage/flowers.foliage.ron".into(),
                layer: None,
            },
        ];
        manifest.trees = vec!["foliage/pine.foliage.ron".into()];
        let text = manifest.to_ron();
        assert!(
            text.contains("    grass: [\n        (foliage: \"foliage/grass.foliage.ron\", layer: Some(\"grass\")),\n        (foliage: \"foliage/flowers.foliage.ron\"),\n    ],\n    trees: [\n        \"foliage/pine.foliage.ron\",\n    ],\n    hashes: ["),
            "{text}"
        );
        let back = TerrainManifest::parse(&text, Path::new("t.terrain.ron")).unwrap();
        assert_eq!(back, manifest);
        manifest.grass[0].layer = Some("moss".into());
        assert!(
            manifest
                .validate()
                .unwrap_err()
                .contains("splat layer `moss`, which the terrain doesn't have")
        );
    }

    #[test]
    fn validation() {
        let path = Path::new("bad.terrain.ron");
        let error = |text: &str| TerrainManifest::parse(text, path).unwrap_err().to_string();
        assert!(
            error("(version: 2, tiles: (1, 1), layers: [], hashes: [], future: 3)")
                .contains("version 2 is not supported")
        );
        assert!(
            error("(version: 1, tiles: (0, 1), layers: [(name: \"a\")], hashes: [])")
                .contains("not 0 × 1")
        );
        assert!(
            error("(version: 1, tiles: (65, 1), layers: [(name: \"a\")], hashes: [])")
                .contains("1 to 64 tiles")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [], hashes: [\"0000000000000000\"])")
                .contains("1 to 8 layers")
        );
        assert!(
            error(
                "(version: 1, tiles: (1, 1), layers: [(name: \"a\"), (name: \"a\")], hashes: [\"0000000000000000\"])"
            )
            .contains("two layers are named `a`")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [(name: \" \")], hashes: [\"0000000000000000\"])")
                .contains("layer 0 has no name")
        );
        assert!(
            error("(version: 1, tiles: (2, 1), layers: [(name: \"a\")], hashes: [\"0000000000000000\"])")
                .contains("1 tile hashes are listed, but 2 × 1 tiles need 2")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [(name: \"a\")], hashes: [\"xyz\"])")
                .contains("`xyz` is not a tile hash")
        );
        assert!(
            error("(version: 1, tiles: (1, 1), layers: [(name: \"a\")], hashes: [\"0000000000000000\"], extra: 1)")
                .contains("extra")
        );
        assert!(error("(tiles: (1, 1))").contains("version"));
        let one_layer = |layer: &str, top: &str| {
            error(&format!(
                "(version: 1, tiles: (1, 1), {top} layers: [(name: \"a\"{layer})], hashes: [\"0000000000000000\"])"
            ))
        };
        assert!(one_layer(", size: 0.0", "").contains("layer `a` has size 0"));
        assert!(one_layer(", albedo: (2.0, 0.0, 0.0)", "").contains("between 0 and 1"));
        assert!(one_layer(", roughness: -1.0", "").contains("between 0 and 1"));
        assert!(one_layer(", normal_scale: -1.0", "").contains("not negative"));
        assert!(
            one_layer(", normal_texture: Some(\"\")", "")
                .contains("layer `a` names an empty normal texture")
        );
        assert!(one_layer("", "height_blend: 0.0,").contains("height_blend"));
        assert!(one_layer("", "macro_variation: 1.5,").contains("macro_variation"));
        assert!(one_layer("", "far_scale: -1.0,").contains("far_scale"));
        assert!(one_layer("", "specular: 2.0,").contains("specular"));
    }

    #[test]
    fn tile_files_sit_beside_the_manifest() {
        let manifest = Path::new("terrain/island.terrain.ron");
        assert_eq!(
            tile_path(manifest, 3, 7),
            Path::new("terrain/island_tiles/3_7.tile")
        );
        assert_eq!(tile_dir(Path::new("plain.ron")), Path::new("plain_tiles"));
        let manifest = self::manifest();
        assert_eq!(manifest.tile_coords().collect::<Vec<_>>(), [(0, 0), (1, 0)]);
        assert_eq!(manifest.tile_index(1, 0), 1);
        assert_eq!(manifest.layer_index("grass"), Some(0));
        assert_ne!(
            manifest.content_hash(),
            TerrainManifest::new((2, 1), vec![]).content_hash()
        );
    }
}
