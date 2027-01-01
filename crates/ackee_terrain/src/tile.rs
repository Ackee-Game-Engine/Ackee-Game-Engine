//! One terrain tile: heights, splat weights, holes, foliage density and painted trees.
//!
//! ```text
//! header    magic "ACKTTILE", u32 version (1 or 2), u32 vertex resolution (257)
//! heights   257 × 257 u16, row by row (rows along +Z, columns along +X)
//! splat     two RGBA8 maps of 257 × 257 texels: layers 0–3, then layers 4–7
//! holes     256 × 256 cells, one bit each (1 = hole), row by row, least significant bit first
//! density   256 × 256 cells, one byte each (foliage density, 255 = full)
//! trees     version 2 only: u32 count, then per tree f32 column and row (in cells from the
//!           tile's −X−Z corner), f32 yaw (radians), f32 scale, u8 tree layer, 3 zero bytes
//! ```
//!
//! A tile without trees is written as version 1, so tiles saved before trees existed keep
//! their bytes and hashes. Integers and floats are little-endian. Heights and splat weights sit on vertices, so a tile's last row
//! and column repeat its neighbour's first; holes and density belong to cells.
//!
//! **Larger tiles (Phase 55b).** A manifest may store its tiles at 512, 1024 or 2048 cells a
//! side ([`TILE_CELL_SIZES`]): the same layout with the header's vertex resolution 513, 1025 or
//! 2049, every section sized by it, and trees placed in cells of the whole stored tile. The
//! runtime never holds one whole: [`decode_pages`] cuts it into the 256-cell [`TileData`]
//! pages everything else streams, draws and collides, and [`encode_pages`] puts them back, so
//! a large-tile terrain is, once loaded, exactly the terrain of 256-cell tiles it is cut into.

use crate::TerrainError;

mod patch;

/// Height and splat samples along each side of a tile.
pub const VERTEX_RESOLUTION: u32 = 257;
/// Cells along each side of a tile.
pub const CELL_RESOLUTION: u32 = VERTEX_RESOLUTION - 1;
/// Splat layers a tile can blend.
pub const MAX_LAYERS: usize = 8;
/// Cells along a side of a stored tile a manifest may ask for (Phase 55b): today's 256, or a
/// larger tile holding 2 × 2, 4 × 4 or 8 × 8 pages of 256.
pub const TILE_CELL_SIZES: [u32; 4] = [256, 512, 1024, 2048];

pub const MAGIC: &[u8; 8] = b"ACKTTILE";
/// The newest tile version (with trees); version 1 has none.
pub const VERSION: u32 = 2;
/// Trees a tile holds at most.
pub const MAX_TREES: usize = 65536;
const TREE_SIZE: usize = 20;

const VERTICES: usize = (VERTEX_RESOLUTION * VERTEX_RESOLUTION) as usize;
const CELLS: usize = (CELL_RESOLUTION * CELL_RESOLUTION) as usize;
const HEADER_SIZE: usize = 8 + 4 + 4;
/// The size of an encoded tile without trees.
pub const ENCODED_SIZE: usize =
    HEADER_SIZE + VERTICES * 2 + VERTICES * 8 + CELLS.div_ceil(8) + CELLS;

/// A tree painted on a tile. Its height comes from the ground under it when it is placed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TreeInstance {
    /// Position in cells from the tile's −X−Z corner (0 to 256 along each axis).
    pub column: f32,
    pub row: f32,
    /// Rotation around +Y in radians.
    pub yaw: f32,
    pub scale: f32,
    /// Index into the manifest's `trees` list.
    pub layer: u8,
}

/// The data of one tile. Coordinates are `(column, row)`: columns run along +X, rows along +Z.
#[derive(Clone, PartialEq)]
pub struct TileData {
    heights: Vec<u16>,
    splat: [Vec<u8>; 2],
    holes: Vec<u8>,
    density: Vec<u8>,
    trees: Vec<TreeInstance>,
}

impl std::fmt::Debug for TileData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (min, max) = self.height_range();
        f.debug_struct("TileData")
            .field("heights", &(min..=max))
            .field(
                "holes",
                &self.holes.iter().map(|b| b.count_ones()).sum::<u32>(),
            )
            .field("trees", &self.trees.len())
            .finish_non_exhaustive()
    }
}

impl Default for TileData {
    fn default() -> Self {
        Self::flat(0)
    }
}

impl TileData {
    /// A tile at one height, painted entirely with layer 0, without holes or foliage.
    pub fn flat(height: u16) -> Self {
        let mut first = vec![0; VERTICES * 4];
        first
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|texel| texel[0] = 255);
        Self {
            heights: vec![height; VERTICES],
            splat: [first, vec![0; VERTICES * 4]],
            holes: vec![0; CELLS.div_ceil(8)],
            density: vec![0; CELLS],
            trees: Vec::new(),
        }
    }

    /// The height sample at a vertex, 0 to 65535 (the terrain's height scale).
    pub fn height(&self, column: u32, row: u32) -> u16 {
        self.heights[vertex(column, row)]
    }

    pub fn set_height(&mut self, column: u32, row: u32, height: u16) {
        self.heights[vertex(column, row)] = height;
    }

    /// Every height sample, row by row.
    pub fn heights(&self) -> &[u16] {
        &self.heights
    }

    pub fn heights_mut(&mut self) -> &mut [u16] {
        &mut self.heights
    }

    /// The lowest and highest height samples.
    pub fn height_range(&self) -> (u16, u16) {
        self.heights
            .iter()
            .fold((u16::MAX, u16::MIN), |(lo, hi), &h| (lo.min(h), hi.max(h)))
    }

    /// The eight layer weights at a vertex (0 to 255 each; they need not add up to 255).
    pub fn splat(&self, column: u32, row: u32) -> [u8; MAX_LAYERS] {
        let i = vertex(column, row) * 4;
        let mut weights = [0; MAX_LAYERS];
        weights[..4].copy_from_slice(&self.splat[0][i..i + 4]);
        weights[4..].copy_from_slice(&self.splat[1][i..i + 4]);
        weights
    }

    pub fn set_splat(&mut self, column: u32, row: u32, weights: [u8; MAX_LAYERS]) {
        let i = vertex(column, row) * 4;
        self.splat[0][i..i + 4].copy_from_slice(&weights[..4]);
        self.splat[1][i..i + 4].copy_from_slice(&weights[4..]);
    }

    /// Splat map 0 (layers 0–3) or 1 (layers 4–7) as RGBA8 texels, row by row.
    pub fn splat_map(&self, map: usize) -> &[u8] {
        &self.splat[map]
    }

    /// Whether a cell is a hole: no ground to render or collide with.
    pub fn is_hole(&self, column: u32, row: u32) -> bool {
        let i = cell(column, row);
        self.holes[i / 8] & (1 << (i % 8)) != 0
    }

    pub fn set_hole(&mut self, column: u32, row: u32, hole: bool) {
        let i = cell(column, row);
        if hole {
            self.holes[i / 8] |= 1 << (i % 8);
        } else {
            self.holes[i / 8] &= !(1 << (i % 8));
        }
    }

    /// Whether any cell is a hole.
    pub fn has_holes(&self) -> bool {
        self.holes.iter().any(|&b| b != 0)
    }

    /// The hole mask, one bit per cell row by row, least significant bit first.
    pub fn hole_bits(&self) -> &[u8] {
        &self.holes
    }

    /// Foliage density of a cell, 0 to 255.
    pub fn density(&self, column: u32, row: u32) -> u8 {
        self.density[cell(column, row)]
    }

    pub fn set_density(&mut self, column: u32, row: u32, density: u8) {
        self.density[cell(column, row)] = density;
    }

    /// The foliage density map, one byte per cell row by row.
    pub fn density_map(&self) -> &[u8] {
        &self.density
    }

    /// The painted trees.
    pub fn trees(&self) -> &[TreeInstance] {
        &self.trees
    }

    /// Replaces the painted trees (at most [`MAX_TREES`]; positions are clamped onto the tile).
    pub fn set_trees(&mut self, trees: Vec<TreeInstance>) {
        let limit = CELL_RESOLUTION as f32;
        self.trees = trees
            .into_iter()
            .take(MAX_TREES)
            .map(|tree| TreeInstance {
                column: tree.column.clamp(0.0, limit),
                row: tree.row.clamp(0.0, limit),
                ..tree
            })
            .collect();
    }

    /// The tile in its file form: version 1 without trees, version 2 with them.
    pub fn encode(&self) -> Vec<u8> {
        let version: u32 = if self.trees.is_empty() { 1 } else { VERSION };
        let mut out = Vec::with_capacity(ENCODED_SIZE + 4 + self.trees.len() * TREE_SIZE);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&VERTEX_RESOLUTION.to_le_bytes());
        for height in &self.heights {
            out.extend_from_slice(&height.to_le_bytes());
        }
        out.extend_from_slice(&self.splat[0]);
        out.extend_from_slice(&self.splat[1]);
        out.extend_from_slice(&self.holes);
        out.extend_from_slice(&self.density);
        if version == VERSION {
            out.extend_from_slice(&(self.trees.len() as u32).to_le_bytes());
            for tree in &self.trees {
                for value in [tree.column, tree.row, tree.yaw, tree.scale] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
                out.extend_from_slice(&[tree.layer, 0, 0, 0]);
            }
        }
        out
    }

    /// Reads a tile file's bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if !bytes.starts_with(MAGIC) {
            return Err("not a terrain tile".into());
        }
        let word = |at: usize| {
            bytes
                .get(at..at + 4)
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        };
        let version = word(8).ok_or("the terrain tile is truncated")?;
        if !(1..=VERSION).contains(&version) {
            return Err(format!(
                "terrain tile version {version} is not supported (expected 1 to {VERSION})"
            ));
        }
        let resolution = word(12).ok_or("the terrain tile is truncated")?;
        if resolution != VERTEX_RESOLUTION {
            return Err(format!(
                "terrain tiles have {VERTEX_RESOLUTION} samples along each side, not {resolution}"
            ));
        }
        let trees = if version == 1 {
            0
        } else {
            word(ENCODED_SIZE).ok_or("the terrain tile is truncated")? as usize
        };
        if trees > MAX_TREES {
            return Err(format!(
                "the terrain tile has {trees} trees, more than {MAX_TREES}"
            ));
        }
        let expected = if version == 1 {
            ENCODED_SIZE
        } else {
            ENCODED_SIZE + 4 + trees * TREE_SIZE
        };
        if bytes.len() != expected {
            return Err(format!(
                "the terrain tile is truncated or has trailing bytes ({} bytes, expected {expected})",
                bytes.len()
            ));
        }
        let mut rest = &bytes[HEADER_SIZE..];
        let mut take = |n: usize| {
            let (head, tail) = rest.split_at(n);
            rest = tail;
            head
        };
        let heights = take(VERTICES * 2)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| u16::from_le_bytes(b))
            .collect();
        let splat = [take(VERTICES * 4).to_vec(), take(VERTICES * 4).to_vec()];
        let holes = take(CELLS.div_ceil(8)).to_vec();
        let density = take(CELLS).to_vec();
        let mut tree_list = Vec::with_capacity(trees);
        if version > 1 {
            take(4);
            for _ in 0..trees {
                let record = take(TREE_SIZE);
                let float = |at: usize| f32::from_le_bytes(record[at..at + 4].try_into().unwrap());
                let tree = TreeInstance {
                    column: float(0),
                    row: float(4),
                    yaw: float(8),
                    scale: float(12),
                    layer: record[16],
                };
                let limit = CELL_RESOLUTION as f32;
                let valid = (0.0..=limit).contains(&tree.column)
                    && (0.0..=limit).contains(&tree.row)
                    && tree.yaw.is_finite()
                    && tree.scale.is_finite()
                    && tree.scale > 0.0;
                if !valid {
                    return Err(format!("the terrain tile has a broken tree: {tree:?}"));
                }
                tree_list.push(tree);
            }
        }
        Ok(Self {
            heights,
            splat,
            holes,
            density,
            trees: tree_list,
        })
    }

    /// Reads a tile file.
    pub fn load(path: &std::path::Path) -> Result<Self, TerrainError> {
        let bytes = ackee_vfs::read(path).map_err(|source| TerrainError::Io {
            path: path.into(),
            source,
        })?;
        Self::decode(&bytes).map_err(|message| TerrainError::Invalid {
            path: path.into(),
            message,
        })
    }
}

/// A stored tile of `cells` cells a side (one of [`TILE_CELL_SIZES`]) in its file form, from
/// its pages of 256 cells row by row (`pages[z × k + x]`, `k = cells / 256`). Shared edges are
/// taken from the page that starts there (the last row and column from the last page), and
/// trees are written in cells of the whole tile, page by page. For 256 cells it is exactly
/// [`TileData::encode`].
pub fn encode_pages(cells: u32, pages: &[TileData]) -> Vec<u8> {
    let k = cells / CELL_RESOLUTION;
    assert!(
        TILE_CELL_SIZES.contains(&cells) && pages.len() == (k * k) as usize,
        "{} pages are not a stored tile of {cells} cells",
        pages.len()
    );
    if k == 1 {
        return pages[0].encode();
    }
    let resolution = cells + 1;
    let page = |px: u32, pz: u32| &pages[(pz * k + px) as usize];
    // Which page holds vertex `v` along an axis, and where in it.
    let at = |v: u32| {
        let p = (v / CELL_RESOLUTION).min(k - 1);
        (p, v - p * CELL_RESOLUTION)
    };
    let mut trees = Vec::new();
    for pz in 0..k {
        for px in 0..k {
            for tree in page(px, pz).trees() {
                trees.push(TreeInstance {
                    column: tree.column + (px * CELL_RESOLUTION) as f32,
                    row: tree.row + (pz * CELL_RESOLUTION) as f32,
                    ..*tree
                });
            }
        }
    }
    let version: u32 = if trees.is_empty() { 1 } else { VERSION };
    let vertices = (resolution * resolution) as usize;
    let cell_count = (cells * cells) as usize;
    let mut out = Vec::with_capacity(
        HEADER_SIZE + vertices * 10 + cell_count.div_ceil(8) + cell_count + 4 + trees.len() * 20,
    );
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&resolution.to_le_bytes());
    for row in 0..resolution {
        let (pz, r) = at(row);
        for column in 0..resolution {
            let (px, c) = at(column);
            out.extend_from_slice(&page(px, pz).height(c, r).to_le_bytes());
        }
    }
    for map in 0..2 {
        for row in 0..resolution {
            let (pz, r) = at(row);
            for column in 0..resolution {
                let (px, c) = at(column);
                let i = vertex(c, r) * 4;
                out.extend_from_slice(&page(px, pz).splat[map][i..i + 4]);
            }
        }
    }
    let mut holes = vec![0u8; cell_count.div_ceil(8)];
    let mut density = vec![0u8; cell_count];
    for row in 0..cells {
        let (pz, r) = (row / CELL_RESOLUTION, row % CELL_RESOLUTION);
        for column in 0..cells {
            let (px, c) = (column / CELL_RESOLUTION, column % CELL_RESOLUTION);
            let i = (row * cells + column) as usize;
            if page(px, pz).is_hole(c, r) {
                holes[i / 8] |= 1 << (i % 8);
            }
            density[i] = page(px, pz).density(c, r);
        }
    }
    out.extend_from_slice(&holes);
    out.extend_from_slice(&density);
    if version == VERSION {
        out.extend_from_slice(&(trees.len() as u32).to_le_bytes());
        for tree in &trees {
            for value in [tree.column, tree.row, tree.yaw, tree.scale] {
                out.extend_from_slice(&value.to_le_bytes());
            }
            out.extend_from_slice(&[tree.layer, 0, 0, 0]);
        }
    }
    out
}

/// Reads a stored tile of `cells` cells a side into its pages of 256, row by row (see
/// [`encode_pages`]). A tree goes to the page its position is in (one on a shared edge to the
/// page that starts there). For 256 cells it is [`TileData::decode`].
pub fn decode_pages(cells: u32, bytes: &[u8]) -> Result<Vec<TileData>, String> {
    if !TILE_CELL_SIZES.contains(&cells) {
        return Err(format!(
            "terrain tiles have one of {TILE_CELL_SIZES:?} cells along each side, not {cells}"
        ));
    }
    let k = cells / CELL_RESOLUTION;
    if k == 1 {
        return Ok(vec![TileData::decode(bytes)?]);
    }
    if !bytes.starts_with(MAGIC) {
        return Err("not a terrain tile".into());
    }
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    let version = word(8).ok_or("the terrain tile is truncated")?;
    if !(1..=VERSION).contains(&version) {
        return Err(format!(
            "terrain tile version {version} is not supported (expected 1 to {VERSION})"
        ));
    }
    let resolution = word(12).ok_or("the terrain tile is truncated")?;
    if resolution != cells + 1 {
        return Err(format!(
            "the terrain's tiles have {} samples along each side, not {resolution}",
            cells + 1
        ));
    }
    let vertices = (resolution * resolution) as usize;
    let cell_count = (cells * cells) as usize;
    let fixed = HEADER_SIZE + vertices * 10 + cell_count.div_ceil(8) + cell_count;
    let trees = if version == 1 {
        0
    } else {
        word(fixed).ok_or("the terrain tile is truncated")? as usize
    };
    let most = MAX_TREES * (k * k) as usize;
    if trees > most {
        return Err(format!(
            "the terrain tile has {trees} trees, more than {most}"
        ));
    }
    let expected = if version == 1 {
        fixed
    } else {
        fixed + 4 + trees * TREE_SIZE
    };
    if bytes.len() != expected {
        return Err(format!(
            "the terrain tile is truncated or has trailing bytes ({} bytes, expected {expected})",
            bytes.len()
        ));
    }
    let heights = &bytes[HEADER_SIZE..HEADER_SIZE + vertices * 2];
    let splat = [
        &bytes[HEADER_SIZE + vertices * 2..HEADER_SIZE + vertices * 6],
        &bytes[HEADER_SIZE + vertices * 6..HEADER_SIZE + vertices * 10],
    ];
    let holes_at = HEADER_SIZE + vertices * 10;
    let holes = &bytes[holes_at..holes_at + cell_count.div_ceil(8)];
    let density = &bytes[holes_at + cell_count.div_ceil(8)..fixed];
    let mut pages = vec![TileData::flat(0); (k * k) as usize];
    for pz in 0..k {
        for px in 0..k {
            let page = &mut pages[(pz * k + px) as usize];
            for r in 0..VERTEX_RESOLUTION {
                for c in 0..VERTEX_RESOLUTION {
                    let big = ((pz * CELL_RESOLUTION + r) * resolution + px * CELL_RESOLUTION + c)
                        as usize;
                    let small = vertex(c, r);
                    page.heights[small] =
                        u16::from_le_bytes([heights[big * 2], heights[big * 2 + 1]]);
                    for (to, from) in page.splat.iter_mut().zip(&splat) {
                        to[small * 4..small * 4 + 4].copy_from_slice(&from[big * 4..big * 4 + 4]);
                    }
                }
            }
            for r in 0..CELL_RESOLUTION {
                for c in 0..CELL_RESOLUTION {
                    let big =
                        ((pz * CELL_RESOLUTION + r) * cells + px * CELL_RESOLUTION + c) as usize;
                    page.set_hole(c, r, holes[big / 8] & (1 << (big % 8)) != 0);
                    page.set_density(c, r, density[big]);
                }
            }
        }
    }
    if version > 1 {
        let mut per_page: Vec<Vec<TreeInstance>> = vec![Vec::new(); (k * k) as usize];
        let limit = cells as f32;
        for i in 0..trees {
            let at = fixed + 4 + i * TREE_SIZE;
            let record = &bytes[at..at + TREE_SIZE];
            let float = |at: usize| f32::from_le_bytes(record[at..at + 4].try_into().unwrap());
            let tree = TreeInstance {
                column: float(0),
                row: float(4),
                yaw: float(8),
                scale: float(12),
                layer: record[16],
            };
            let valid = (0.0..=limit).contains(&tree.column)
                && (0.0..=limit).contains(&tree.row)
                && tree.yaw.is_finite()
                && tree.scale.is_finite()
                && tree.scale > 0.0;
            if !valid {
                return Err(format!("the terrain tile has a broken tree: {tree:?}"));
            }
            let page = |v: f32| ((v / CELL_RESOLUTION as f32) as u32).min(k - 1);
            let (px, pz) = (page(tree.column), page(tree.row));
            per_page[(pz * k + px) as usize].push(TreeInstance {
                column: tree.column - (px * CELL_RESOLUTION) as f32,
                row: tree.row - (pz * CELL_RESOLUTION) as f32,
                ..tree
            });
        }
        for (page, trees) in pages.iter_mut().zip(per_page) {
            if trees.len() > MAX_TREES {
                return Err(format!(
                    "a page of the terrain tile has {} trees, more than {MAX_TREES}",
                    trees.len()
                ));
            }
            page.trees = trees;
        }
    }
    Ok(pages)
}

/// A rectangle of a tile's vertices, columns `column..column + width` and rows
/// `row..row + height`: what an edit changed. The cells it covers are the same ranges without
/// the tile's last column and row of vertices ([`cells`](Self::cells)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileRect {
    pub column: u32,
    pub row: u32,
    pub width: u32,
    pub height: u32,
}

impl TileRect {
    /// Every vertex of a tile.
    pub const FULL: Self = Self {
        column: 0,
        row: 0,
        width: VERTEX_RESOLUTION,
        height: VERTEX_RESOLUTION,
    };

    /// The rectangle from vertex `(column0, row0)` to `(column1, row1)` inclusive, clipped to
    /// the tile. `None` when nothing of it is on the tile.
    pub fn from_corners(column0: i64, row0: i64, column1: i64, row1: i64) -> Option<Self> {
        let last = i64::from(VERTEX_RESOLUTION - 1);
        let (c0, c1) = (column0.max(0), column1.min(last));
        let (r0, r1) = (row0.max(0), row1.min(last));
        (c0 <= c1 && r0 <= r1).then(|| Self {
            column: c0 as u32,
            row: r0 as u32,
            width: (c1 - c0 + 1) as u32,
            height: (r1 - r0 + 1) as u32,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// The smallest rectangle holding both.
    pub fn union(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let column = self.column.min(other.column);
        let row = self.row.min(other.row);
        Self {
            column,
            row,
            width: (self.column + self.width).max(other.column + other.width) - column,
            height: (self.row + self.height).max(other.row + other.height) - row,
        }
    }

    /// The cells the rectangle covers: its columns and rows that start a cell.
    pub fn cells(&self) -> Self {
        let clip =
            |start: u32, size: u32| (start + size).min(CELL_RESOLUTION).saturating_sub(start);
        Self {
            column: self.column.min(CELL_RESOLUTION),
            row: self.row.min(CELL_RESOLUTION),
            width: clip(self.column, self.width),
            height: clip(self.row, self.height),
        }
    }

    /// Whether a point in cells (as trees are placed) is on one of the rectangle's cells.
    pub fn contains_cell_point(&self, column: f32, row: f32) -> bool {
        let cells = self.cells();
        column >= cells.column as f32
            && column < (cells.column + cells.width) as f32
            && row >= cells.row as f32
            && row < (cells.row + cells.height) as f32
    }
}

fn vertex(column: u32, row: u32) -> usize {
    assert!(
        column < VERTEX_RESOLUTION && row < VERTEX_RESOLUTION,
        "vertex ({column}, {row}) is outside the tile"
    );
    (row * VERTEX_RESOLUTION + column) as usize
}

fn cell(column: u32, row: u32) -> usize {
    assert!(
        column < CELL_RESOLUTION && row < CELL_RESOLUTION,
        "cell ({column}, {row}) is outside the tile"
    );
    (row * CELL_RESOLUTION + column) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_clip_join_and_cover_cells() {
        let rect = TileRect::from_corners(-3, 250, 4, 300).unwrap();
        assert_eq!(
            rect,
            TileRect {
                column: 0,
                row: 250,
                width: 5,
                height: 7
            }
        );
        assert!(TileRect::from_corners(257, 0, 300, 10).is_none());
        let cells = rect.cells();
        assert_eq!(
            (cells.column, cells.width, cells.row, cells.height),
            (0, 5, 250, 6)
        );
        let joined = rect.union(&TileRect::from_corners(10, 10, 12, 11).unwrap());
        assert_eq!(
            (joined.column, joined.row, joined.width, joined.height),
            (0, 10, 13, 247)
        );
        assert_eq!(TileRect::FULL.cells().width, CELL_RESOLUTION);
        assert!(rect.contains_cell_point(4.5, 255.9));
        assert!(!rect.contains_cell_point(5.0, 251.0));
    }

    #[test]
    fn round_trips() {
        let mut tile = TileData::flat(1000);
        tile.set_height(256, 0, 65535);
        tile.set_height(3, 200, 7);
        tile.set_splat(10, 11, [1, 2, 3, 4, 5, 6, 7, 8]);
        tile.set_hole(255, 255, true);
        tile.set_hole(0, 1, true);
        tile.set_density(17, 3, 200);
        let bytes = tile.encode();
        assert_eq!(bytes.len(), ENCODED_SIZE);
        let back = TileData::decode(&bytes).unwrap();
        assert_eq!(back, tile);
        assert_eq!(back.height(256, 0), 65535);
        assert_eq!(back.splat(10, 11), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(back.splat(0, 0), [255, 0, 0, 0, 0, 0, 0, 0]);
        assert!(back.is_hole(255, 255) && back.is_hole(0, 1) && !back.is_hole(1, 0));
        assert_eq!(back.density(17, 3), 200);
        assert_eq!(back.height_range(), (7, 65535));
        tile.set_hole(0, 1, false);
        assert!(!tile.is_hole(0, 1));

        // Without trees a tile stays version 1; with them it is version 2.
        assert_eq!(&bytes[8..12], &1u32.to_le_bytes());
        let trees = vec![
            TreeInstance {
                column: 12.5,
                row: 300.0,
                yaw: 1.25,
                scale: 1.5,
                layer: 2,
            },
            TreeInstance {
                column: 0.0,
                row: 0.25,
                yaw: -3.0,
                scale: 0.75,
                layer: 0,
            },
        ];
        tile.set_trees(trees);
        assert_eq!(tile.trees()[0].row, 256.0, "clamped onto the tile");
        let bytes = tile.encode();
        assert_eq!(&bytes[8..12], &2u32.to_le_bytes());
        assert_eq!(bytes.len(), ENCODED_SIZE + 4 + 2 * 20);
        assert_eq!(TileData::decode(&bytes).unwrap(), tile);
    }

    /// Phase 55b: a stored tile of 512 cells is its four pages, and back.
    #[test]
    fn a_large_tile_is_its_pages_and_back() {
        let mut pages: Vec<TileData> = Vec::new();
        for pz in 0..2u32 {
            for px in 0..2u32 {
                let mut page = TileData::flat(0);
                for r in 0..VERTEX_RESOLUTION {
                    for c in 0..VERTEX_RESOLUTION {
                        // One function of the whole tile's vertex, so shared edges agree.
                        let (x, z) = (px * 256 + c, pz * 256 + r);
                        page.set_height(c, r, ((x * 37 + z * 101) % 65_000) as u16);
                        page.set_splat(c, r, [(x % 251) as u8, (z % 241) as u8, 0, 0, 0, 0, 0, 0]);
                    }
                }
                page.set_hole(px * 10, pz * 20, true);
                page.set_density(5, 7 + px + pz, 99);
                page.set_trees(vec![TreeInstance {
                    column: 12.5 + px as f32,
                    row: 100.0 + pz as f32,
                    yaw: 0.5,
                    scale: 1.25,
                    layer: (px + 2 * pz) as u8,
                }]);
                pages.push(page);
            }
        }
        let bytes = encode_pages(512, &pages);
        assert_eq!(&bytes[12..16], &513u32.to_le_bytes());
        let back = decode_pages(512, &bytes).unwrap();
        assert_eq!(back, pages);
        assert_eq!(encode_pages(512, &back), bytes, "byte for byte again");
        // The page's own form is unchanged for 256.
        assert_eq!(encode_pages(256, &pages[..1]), pages[0].encode());
        assert_eq!(
            decode_pages(256, &pages[0].encode()).unwrap(),
            vec![pages[0].clone()]
        );
        // A file of the wrong size is refused, not misread.
        assert!(decode_pages(1024, &bytes).unwrap_err().contains("not 513"));
        assert!(
            decode_pages(512, &pages[0].encode())
                .unwrap_err()
                .contains("not 257")
        );
        assert!(decode_pages(300, &bytes).unwrap_err().contains("not 300"));
        assert!(
            decode_pages(512, &bytes[..bytes.len() - 1])
                .unwrap_err()
                .contains("truncated")
        );
    }

    #[test]
    fn refuses_broken_files() {
        let bytes = TileData::flat(0).encode();
        assert_eq!(
            TileData::decode(b"ACKMODEL").unwrap_err(),
            "not a terrain tile"
        );
        assert!(
            TileData::decode(&bytes[..bytes.len() - 1])
                .unwrap_err()
                .contains("truncated")
        );
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(TileData::decode(&longer).unwrap_err().contains("trailing"));
        let mut version = bytes.clone();
        version[8] = 9;
        assert!(
            TileData::decode(&version)
                .unwrap_err()
                .contains("version 9 is not supported")
        );
        // A version 2 tile with a tree off the tile.
        let mut treed = TileData::flat(0);
        treed.set_trees(vec![TreeInstance {
            column: 1.0,
            row: 1.0,
            yaw: 0.0,
            scale: 1.0,
            layer: 0,
        }]);
        let mut broken = treed.encode();
        broken[ENCODED_SIZE + 4..ENCODED_SIZE + 8].copy_from_slice(&(-3.0f32).to_le_bytes());
        assert!(
            TileData::decode(&broken)
                .unwrap_err()
                .contains("broken tree")
        );
        let whole = treed.encode();
        assert!(
            TileData::decode(&whole[..whole.len() - 1])
                .unwrap_err()
                .contains("truncated")
        );
        let mut resolution = bytes;
        resolution[12..16].copy_from_slice(&129u32.to_le_bytes());
        assert!(
            TileData::decode(&resolution)
                .unwrap_err()
                .contains("not 129")
        );
        assert!(
            TileData::decode(&MAGIC[..])
                .unwrap_err()
                .contains("truncated")
        );
    }
}
