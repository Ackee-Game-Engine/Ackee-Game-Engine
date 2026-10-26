//! A whole terrain in memory: its manifest and every tile.

use std::path::{Path, PathBuf};

use crate::manifest::{TerrainLayer, TerrainManifest, tile_dir, tile_path};
use crate::tile::{CELL_RESOLUTION, TileData, VERTEX_RESOLUTION};
use crate::{TerrainError, TileSource};

/// A terrain with all of its tiles loaded, for tools, cooking and tests. Games stream tiles
/// instead.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainAsset {
    pub manifest: TerrainManifest,
    /// Tiles row by row, as [`TerrainManifest::tile_index`] numbers them.
    tiles: Vec<TileData>,
}

/// What [`TerrainAsset::save`] wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveReport {
    /// The tiles whose files were written; the others were unchanged on disk.
    pub written: Vec<(u32, u32)>,
    /// Whether the manifest changed.
    pub manifest_written: bool,
}

impl TerrainAsset {
    /// A flat terrain at height 0, painted with the first layer.
    pub fn new(tiles: (u32, u32), layers: Vec<TerrainLayer>) -> Self {
        let manifest = TerrainManifest::new(tiles, layers);
        let tiles = vec![TileData::flat(0); manifest.tile_count()];
        let mut asset = Self { manifest, tiles };
        asset.update_hashes();
        asset
    }

    /// A terrain whose heights come from `height(x, z)`, called once for every vertex of the
    /// whole grid (`x` from 0 to `tiles.0 × 256`, `z` likewise), so tile edges match.
    pub fn from_heights(
        tiles: (u32, u32),
        layers: Vec<TerrainLayer>,
        mut height: impl FnMut(u32, u32) -> u16,
    ) -> Self {
        let mut asset = Self::new(tiles, layers);
        for (tx, tz) in asset.manifest.tile_coords() {
            let tile = asset.tile_mut(tx, tz);
            for row in 0..VERTEX_RESOLUTION {
                for column in 0..VERTEX_RESOLUTION {
                    let h = height(tx * CELL_RESOLUTION + column, tz * CELL_RESOLUTION + row);
                    tile.set_height(column, row, h);
                }
            }
        }
        asset.update_hashes();
        asset
    }

    /// Reads a manifest and every tile, checking each tile against its recorded hash. A
    /// terrain of larger tiles (Phase 55b) is read file by file and held as its pages.
    pub fn load(path: &Path) -> Result<Self, TerrainError> {
        let manifest = TerrainManifest::load(path)?;
        if manifest.pages_per_tile() == 1 {
            let tiles = manifest
                .tile_coords()
                .map(|(x, z)| load_tile(path, &manifest, x, z))
                .collect::<Result<_, _>>()?;
            return Ok(Self { manifest, tiles });
        }
        let mut tiles = vec![TileData::default(); manifest.tile_count()];
        for (x, z) in manifest.stored_coords() {
            for (page, data) in load_stored_tile(path, &manifest, x, z)? {
                tiles[manifest.tile_index(page.0, page.1)] = data;
            }
        }
        Ok(Self { manifest, tiles })
    }

    /// The file form of stored tile `(x, z)`: its pages put together (Phase 55b), or the one
    /// tile's own for 256-cell tiles.
    pub fn encode_stored(&self, x: u32, z: u32) -> Vec<u8> {
        let pages: Vec<TileData> = self
            .manifest
            .pages_of(x, z)
            .into_iter()
            .map(|(px, pz)| self.tile(px, pz).clone())
            .collect();
        crate::tile::encode_pages(self.manifest.tile_cells, &pages)
    }

    pub fn tile(&self, x: u32, z: u32) -> &TileData {
        &self.tiles[self.manifest.tile_index(x, z)]
    }

    /// A tile to edit. Call [`update_hashes`](Self::update_hashes) (or save) afterwards.
    pub fn tile_mut(&mut self, x: u32, z: u32) -> &mut TileData {
        let index = self.manifest.tile_index(x, z);
        &mut self.tiles[index]
    }

    /// Records every tile's current content hash in the manifest (each page of a larger
    /// tile its file's).
    pub fn update_hashes(&mut self) {
        if self.manifest.pages_per_tile() == 1 {
            self.manifest.hashes = self
                .tiles
                .iter()
                .map(|tile| ackee_vfs::content_hash(&tile.encode()))
                .collect();
            return;
        }
        for (x, z) in self.manifest.stored_coords() {
            let hash = ackee_vfs::content_hash(&self.encode_stored(x, z));
            for (px, pz) in self.manifest.pages_of(x, z) {
                let index = self.manifest.tile_index(px, pz);
                self.manifest.hashes[index] = hash;
            }
        }
    }

    /// Writes the manifest and the tiles to disk. A tile is written only when its content
    /// differs from what the manifest on disk records (or its file is missing), and the
    /// manifest only when its text changes, so saving an unchanged terrain touches nothing.
    pub fn save(&mut self, path: &Path) -> Result<SaveReport, TerrainError> {
        self.manifest
            .validate()
            .map_err(|message| TerrainError::Invalid {
                path: path.into(),
                message,
            })?;
        let io = |path: &Path| {
            let path = path.to_path_buf();
            move |source| TerrainError::Io { path, source }
        };
        let previous = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| TerrainManifest::parse(&text, path).ok())
            .filter(|previous| {
                previous.tiles == self.manifest.tiles
                    && previous.tile_cells == self.manifest.tile_cells
            });
        let dir = tile_dir(path);
        std::fs::create_dir_all(&dir).map_err(io(&dir))?;
        let mut report = SaveReport::default();
        if self.manifest.pages_per_tile() > 1 {
            // Larger tiles (Phase 55b): one file a stored tile, from its pages.
            for (x, z) in self.manifest.stored_coords() {
                let bytes = self.encode_stored(x, z);
                let hash = ackee_vfs::content_hash(&bytes);
                let file = tile_path(path, x, z);
                let unchanged = previous
                    .as_ref()
                    .is_some_and(|p| p.stored_hash(x, z) == Some(hash))
                    && file.is_file();
                if !unchanged {
                    std::fs::write(&file, &bytes).map_err(io(&file))?;
                    report.written.push((x, z));
                }
                for (px, pz) in self.manifest.pages_of(x, z) {
                    let index = self.manifest.tile_index(px, pz);
                    self.manifest.hashes[index] = hash;
                }
            }
            let text = self.manifest.to_ron();
            if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
                std::fs::write(path, text).map_err(io(path))?;
                report.manifest_written = true;
            }
            return Ok(report);
        }
        let mut hashes = Vec::with_capacity(self.tiles.len());
        for ((x, z), tile) in self.manifest.tile_coords().zip(&self.tiles) {
            let bytes = tile.encode();
            let hash = ackee_vfs::content_hash(&bytes);
            let index = hashes.len();
            let file = tile_path(path, x, z);
            let unchanged =
                previous.as_ref().is_some_and(|p| p.hashes[index] == hash) && file.is_file();
            if !unchanged {
                std::fs::write(&file, &bytes).map_err(io(&file))?;
                report.written.push((x, z));
            }
            hashes.push(hash);
        }
        self.manifest.hashes = hashes;
        let text = self.manifest.to_ron();
        if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(path, text).map_err(io(path))?;
            report.manifest_written = true;
        }
        Ok(report)
    }

    /// Checks that neighbouring tiles repeat each other's edge heights and splat weights.
    pub fn check_seams(&self) -> Result<(), String> {
        let last = VERTEX_RESOLUTION - 1;
        let (width, depth) = self.manifest.tiles;
        for (x, z) in self.manifest.tile_coords() {
            let tile = self.tile(x, z);
            let compare = |other: (u32, u32), edge: &dyn Fn(u32) -> ((u32, u32), (u32, u32))| {
                let neighbour = self.tile(other.0, other.1);
                for i in 0..VERTEX_RESOLUTION {
                    let (here, there) = edge(i);
                    if tile.height(here.0, here.1) != neighbour.height(there.0, there.1)
                        || tile.splat(here.0, here.1) != neighbour.splat(there.0, there.1)
                    {
                        return Err(format!(
                            "tiles ({x}, {z}) and ({}, {}) differ along their shared edge at vertex {i}",
                            other.0, other.1
                        ));
                    }
                }
                Ok(())
            };
            if x + 1 < width {
                compare((x + 1, z), &|i| ((last, i), (0, i)))?;
            }
            if z + 1 < depth {
                compare((x, z + 1), &|i| ((i, last), (i, 0)))?;
            }
        }
        Ok(())
    }
}

impl TileSource for TerrainAsset {
    fn tiles(&self) -> (u32, u32) {
        self.manifest.tiles
    }

    fn tile(&self, x: u32, z: u32) -> Option<&TileData> {
        let (width, depth) = self.manifest.tiles;
        (x < width && z < depth).then(|| TerrainAsset::tile(self, x, z))
    }
}

/// Reads tile `(x, z)` of the terrain whose manifest (already loaded) is at `manifest_path`,
/// and checks it against the manifest's hash. For a terrain of larger tiles (Phase 55b) it is
/// page `(x, z)`, read from its stored tile's file.
pub fn load_tile(
    manifest_path: &Path,
    manifest: &TerrainManifest,
    x: u32,
    z: u32,
) -> Result<TileData, TerrainError> {
    if manifest.pages_per_tile() > 1 {
        let (stored, _) = manifest.stored_tile_of(x, z);
        return load_stored_tile(manifest_path, manifest, stored.0, stored.1)?
            .into_iter()
            .find(|(page, _)| *page == (x, z))
            .map(|(_, data)| data)
            .ok_or_else(|| TerrainError::Invalid {
                path: tile_path(manifest_path, stored.0, stored.1),
                message: format!("page ({x}, {z}) is not in its tile"),
            });
    }
    let path = tile_path(manifest_path, x, z);
    let bytes = ackee_vfs::read(&path).map_err(|source| TerrainError::Io {
        path: path.clone(),
        source,
    })?;
    decode_tile(&path, manifest.hashes[manifest.tile_index(x, z)], &bytes)
}

/// The pages of a stored tile, each with its place in the terrain's grid of pages.
pub type Pages = Vec<((u32, u32), TileData)>;

/// Reads stored tile `(x, z)`'s file and checks it against its hash: its pages and where
/// each is in the terrain's grid of pages, row by row (Phase 55b). One page for 256-cell
/// tiles.
pub fn load_stored_tile(
    manifest_path: &Path,
    manifest: &TerrainManifest,
    x: u32,
    z: u32,
) -> Result<Pages, TerrainError> {
    let path = tile_path(manifest_path, x, z);
    let hash = manifest
        .stored_hash(x, z)
        .ok_or_else(|| TerrainError::Invalid {
            path: path.clone(),
            message: format!("the terrain has no tile ({x}, {z})"),
        })?;
    let bytes = ackee_vfs::read(&path).map_err(|source| TerrainError::Io {
        path: path.clone(),
        source,
    })?;
    decode_stored_tile(
        &path,
        manifest.tile_cells,
        manifest.pages_of(x, z),
        hash,
        &bytes,
    )
}

/// Decodes a stored tile of `cells` cells a side after checking its bytes against
/// `expected_hash`: its pages, with their places in the grid of pages (`pages`, row by row, as
/// [`TerrainManifest::pages_of`] lists them; see [`load_stored_tile`]).
pub fn decode_stored_tile(
    path: &Path,
    cells: u32,
    pages: Vec<(u32, u32)>,
    expected_hash: u64,
    bytes: &[u8],
) -> Result<Pages, TerrainError> {
    let invalid = |message: String| TerrainError::Invalid {
        path: PathBuf::from(path),
        message,
    };
    let hash = ackee_vfs::content_hash(bytes);
    if hash != expected_hash {
        return Err(invalid(format!(
            "the tile's content hash is {hash:016x}, but the manifest records {expected_hash:016x}; save the terrain again"
        )));
    }
    let data = crate::tile::decode_pages(cells, bytes).map_err(invalid)?;
    Ok(pages.into_iter().zip(data).collect())
}

/// Decodes a tile's bytes after checking them against the hash its manifest records.
pub fn decode_tile(
    path: &Path,
    expected_hash: u64,
    bytes: &[u8],
) -> Result<TileData, TerrainError> {
    let invalid = |message: String| TerrainError::Invalid {
        path: PathBuf::from(path),
        message,
    };
    let hash = ackee_vfs::content_hash(bytes);
    if hash != expected_hash {
        return Err(invalid(format!(
            "the tile's content hash is {hash:016x}, but the manifest records {expected_hash:016x}; save the terrain again"
        )));
    }
    TileData::decode(bytes).map_err(invalid)
}
