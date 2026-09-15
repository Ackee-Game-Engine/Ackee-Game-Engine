//! One terrain tile: heights, splat weights, holes and foliage density.
//!
//! ```text
//! header    magic "ACKTTILE", u32 version, u32 vertex resolution (257)
//! heights   257 × 257 u16, row by row (rows along +Z, columns along +X)
//! splat     two RGBA8 maps of 257 × 257 texels: layers 0–3, then layers 4–7
//! holes     256 × 256 cells, one bit each (1 = hole), row by row, least significant bit first
//! density   256 × 256 cells, one byte each (foliage density, 255 = full)
//! ```
//!
//! Integers are little-endian. Heights and splat weights sit on vertices, so a tile's last row
//! and column repeat its neighbour's first; holes and density belong to cells.

use crate::TerrainError;

/// Height and splat samples along each side of a tile.
pub const VERTEX_RESOLUTION: u32 = 257;
/// Cells along each side of a tile.
pub const CELL_RESOLUTION: u32 = VERTEX_RESOLUTION - 1;
/// Splat layers a tile can blend.
pub const MAX_LAYERS: usize = 8;

pub const MAGIC: &[u8; 8] = b"ACKTTILE";
pub const VERSION: u32 = 1;

const VERTICES: usize = (VERTEX_RESOLUTION * VERTEX_RESOLUTION) as usize;
const CELLS: usize = (CELL_RESOLUTION * CELL_RESOLUTION) as usize;
const HEADER_SIZE: usize = 8 + 4 + 4;
/// The size of an encoded tile.
pub const ENCODED_SIZE: usize =
    HEADER_SIZE + VERTICES * 2 + VERTICES * 8 + CELLS.div_ceil(8) + CELLS;

/// The data of one tile. Coordinates are `(column, row)`: columns run along +X, rows along +Z.
#[derive(Clone, PartialEq, Eq)]
pub struct TileData {
    heights: Vec<u16>,
    splat: [Vec<u8>; 2],
    holes: Vec<u8>,
    density: Vec<u8>,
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

    /// The tile in its file form.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ENCODED_SIZE);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&VERTEX_RESOLUTION.to_le_bytes());
        for height in &self.heights {
            out.extend_from_slice(&height.to_le_bytes());
        }
        out.extend_from_slice(&self.splat[0]);
        out.extend_from_slice(&self.splat[1]);
        out.extend_from_slice(&self.holes);
        out.extend_from_slice(&self.density);
        debug_assert_eq!(out.len(), ENCODED_SIZE);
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
        if version != VERSION {
            return Err(format!(
                "terrain tile version {version} is not supported (expected {VERSION})"
            ));
        }
        let resolution = word(12).ok_or("the terrain tile is truncated")?;
        if resolution != VERTEX_RESOLUTION {
            return Err(format!(
                "terrain tiles have {VERTEX_RESOLUTION} samples along each side, not {resolution}"
            ));
        }
        if bytes.len() != ENCODED_SIZE {
            return Err(format!(
                "the terrain tile is truncated or has trailing bytes ({} bytes, expected {ENCODED_SIZE})",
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
        Ok(Self {
            heights,
            splat,
            holes,
            density,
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
