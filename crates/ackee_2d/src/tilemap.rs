//! Tilemaps: layers of tiles from one tile set, stored in square chunks so a map of a
//! million cells keeps only the chunks it has; the chunks on screen are drawn as sprites,
//! in the same sorted, texture-batched list as every other sprite (ADR 0093).
//!
//! Cells are addressed by integer `(x, y)`, y down as rows are, and may be negative. A
//! layer's cell `(x, y)` covers `x * cell_size[0]` to `(x + 1) * cell_size[0]` across, and
//! row `y` is drawn downward from the map's origin.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::autotile;
use crate::tileset::TileSet;

/// Cells a chunk is on a side.
pub const CHUNK: i32 = 32;
/// An empty cell.
pub const EMPTY: u16 = u16::MAX;
/// The most cells one fill touches, so a fill of an open map stops.
pub const MAX_FILL: usize = 1 << 20;

/// A chunk's cells, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    pub tiles: Vec<u16>,
}

impl Default for Chunk {
    fn default() -> Self {
        Self {
            tiles: vec![EMPTY; (CHUNK * CHUNK) as usize],
        }
    }
}

impl Chunk {
    pub fn is_empty(&self) -> bool {
        self.tiles.iter().all(|&t| t == EMPTY)
    }
}

/// The chunk a cell is in, and its index there.
pub fn chunk_of(x: i32, y: i32) -> ((i32, i32), usize) {
    let (cx, cy) = (x.div_euclid(CHUNK), y.div_euclid(CHUNK));
    let (lx, ly) = (x.rem_euclid(CHUNK), y.rem_euclid(CHUNK));
    ((cx, cy), (ly * CHUNK + lx) as usize)
}

/// One layer of a map.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TileLayer {
    pub name: String,
    /// Higher layers draw on top, as sprites' layers do.
    pub layer: i32,
    /// Whether its tiles' collision shapes make colliders.
    pub collision: bool,
    /// Whether its cells make the navigation grid's walls.
    pub navigation: bool,
    #[serde(with = "chunks_serde")]
    pub chunks: BTreeMap<(i32, i32), Chunk>,
}

impl TileLayer {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    /// The tile at a cell, or [`EMPTY`].
    pub fn get(&self, x: i32, y: i32) -> u16 {
        let (chunk, index) = chunk_of(x, y);
        self.chunks.get(&chunk).map_or(EMPTY, |c| c.tiles[index])
    }

    /// Sets a cell; [`EMPTY`] erases it, and a chunk left empty is dropped.
    pub fn set(&mut self, x: i32, y: i32, tile: u16) {
        let (chunk, index) = chunk_of(x, y);
        if tile == EMPTY {
            if let Some(c) = self.chunks.get_mut(&chunk) {
                c.tiles[index] = EMPTY;
                if c.is_empty() {
                    self.chunks.remove(&chunk);
                }
            }
            return;
        }
        self.chunks.entry(chunk).or_default().tiles[index] = tile;
    }

    /// Every cell that has a tile, chunk by chunk, row by row.
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32, u16)> + '_ {
        self.chunks.iter().flat_map(|(&(cx, cy), chunk)| {
            chunk
                .tiles
                .iter()
                .enumerate()
                .filter(|(_, t)| **t != EMPTY)
                .map(move |(i, &t)| {
                    (
                        cx * CHUNK + i as i32 % CHUNK,
                        cy * CHUNK + i as i32 / CHUNK,
                        t,
                    )
                })
        })
    }

    /// The cells that have tiles: min x, min y, max x, max y (inclusive), or `None`.
    pub fn bounds(&self) -> Option<[i32; 4]> {
        self.cells().fold(None, |bounds, (x, y, _)| {
            Some(match bounds {
                None => [x, y, x, y],
                Some([a, b, c, d]) => [a.min(x), b.min(y), c.max(x), d.max(y)],
            })
        })
    }

    /// Paints a rectangle of cells (inclusive corners) with one tile.
    pub fn rect(&mut self, from: (i32, i32), to: (i32, i32), tile: u16) {
        for y in from.1.min(to.1)..=from.1.max(to.1) {
            for x in from.0.min(to.0)..=from.0.max(to.0) {
                self.set(x, y, tile);
            }
        }
    }

    /// Fills the region of cells that hold what `(x, y)` holds, joined by edges and inside
    /// `bounds` (min x, min y, max x, max y), with `tile`. How many cells changed.
    pub fn fill(&mut self, x: i32, y: i32, tile: u16, bounds: [i32; 4]) -> usize {
        let target = self.get(x, y);
        if target == tile {
            return 0;
        }
        let inside =
            |x: i32, y: i32| x >= bounds[0] && y >= bounds[1] && x <= bounds[2] && y <= bounds[3];
        if !inside(x, y) {
            return 0;
        }
        let mut queue = VecDeque::from([(x, y)]);
        let mut changed = 0;
        self.set(x, y, tile);
        while let Some((x, y)) = queue.pop_front() {
            changed += 1;
            if changed >= MAX_FILL {
                break;
            }
            for (nx, ny) in [(x, y - 1), (x + 1, y), (x, y + 1), (x - 1, y)] {
                if inside(nx, ny) && self.get(nx, ny) == target {
                    self.set(nx, ny, tile);
                    queue.push_back((nx, ny));
                }
            }
        }
        changed
    }

    /// Paints a cell with a terrain and lets it and its eight neighbours choose their tiles
    /// again from the terrain's rule. Cells of other terrains, and plain tiles, are left as
    /// they are.
    pub fn paint_terrain(
        &mut self,
        set: &TileSet,
        terrain: &str,
        x: i32,
        y: i32,
    ) -> Result<(), String> {
        let terrain = set
            .terrain(terrain)
            .ok_or_else(|| format!("the tile set has no terrain `{terrain}`"))?
            .clone();
        self.set(x, y, terrain.first);
        self.retile_around(set, x, y);
        Ok(())
    }

    /// Erases a cell and lets its neighbours of a terrain choose their tiles again, so an edge
    /// appears where the cell was: the rule-aware eraser.
    pub fn erase(&mut self, set: &TileSet, x: i32, y: i32) {
        self.set(x, y, EMPTY);
        self.retile_around(set, x, y);
    }

    /// Lets every terrain cell in the 3 × 3 around `(x, y)` choose its tile again.
    pub fn retile_around(&mut self, set: &TileSet, x: i32, y: i32) {
        for dy in -1..=1 {
            for dx in -1..=1 {
                self.retile(set, x + dx, y + dy);
            }
        }
    }

    /// Lets every terrain cell of the layer choose its tile again.
    pub fn retile_all(&mut self, set: &TileSet) {
        let cells: Vec<(i32, i32)> = self.cells().map(|(x, y, _)| (x, y)).collect();
        for (x, y) in cells {
            self.retile(set, x, y);
        }
    }

    fn retile(&mut self, set: &TileSet, x: i32, y: i32) {
        let Some(terrain) = set.terrain_of(self.get(x, y)) else {
            return;
        };
        let mask = autotile::mask(x, y, |nx, ny| terrain.owns(self.get(nx, ny)));
        let tile = terrain.tile_for(mask);
        self.set(x, y, tile);
    }
}

/// A tilemap: its tile set, its cell size and its layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tilemap {
    /// The `*.tileset.ron`, relative to the asset directory.
    pub tileset: String,
    /// World units a cell, across and down.
    #[serde(default = "unit_cell")]
    pub cell_size: [f32; 2],
    #[serde(default)]
    pub layers: Vec<TileLayer>,
}

fn unit_cell() -> [f32; 2] {
    [1.0, 1.0]
}

impl Tilemap {
    pub fn new(tileset: &str) -> Self {
        Self {
            tileset: tileset.into(),
            cell_size: unit_cell(),
            layers: Vec::new(),
        }
    }

    pub fn layer(&self, name: &str) -> Option<&TileLayer> {
        self.layers.iter().find(|l| l.name == name)
    }

    pub fn layer_mut(&mut self, name: &str) -> Option<&mut TileLayer> {
        self.layers.iter_mut().find(|l| l.name == name)
    }

    /// The cell a point in the map's space falls in (y up, as the world is).
    pub fn cell_at(&self, point: [f32; 2]) -> (i32, i32) {
        (
            (point[0] / self.cell_size[0]).floor() as i32,
            (-point[1] / self.cell_size[1]).floor() as i32,
        )
    }

    /// A cell's centre in the map's space (y up).
    pub fn cell_center(&self, x: i32, y: i32) -> [f32; 2] {
        [
            (x as f32 + 0.5) * self.cell_size[0],
            -(y as f32 + 0.5) * self.cell_size[1],
        ]
    }

    /// Checks the map against its tile set: every tile is in the sheet, and layer names
    /// are unique.
    pub fn validate(&self, set: &TileSet) -> Result<(), String> {
        for (i, layer) in self.layers.iter().enumerate() {
            if self.layers[..i].iter().any(|l| l.name == layer.name) {
                return Err(format!("layer `{}` is listed twice", layer.name));
            }
            if let Some((x, y, tile)) = layer.cells().find(|&(_, _, t)| u32::from(t) >= set.count) {
                return Err(format!(
                    "layer `{}` has tile {tile} at ({x}, {y}), past the sheet's {}",
                    layer.name, set.count
                ));
            }
        }
        Ok(())
    }

    /// A content hash of the map's cells, for the reports and the parity runs.
    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x100_0000_01b3);
            }
        };
        for layer in &self.layers {
            eat(layer.name.as_bytes());
            for (x, y, t) in layer.cells() {
                eat(&x.to_le_bytes());
                eat(&y.to_le_bytes());
                eat(&t.to_le_bytes());
            }
        }
        hash
    }
}

/// Chunks as `(x, y, runs)` with each run `(tile, count)`, so an empty or flat chunk is a few
/// numbers in a scene file.
mod chunks_serde {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{CHUNK, Chunk};

    #[derive(Serialize, Deserialize)]
    struct Stored {
        at: (i32, i32),
        runs: Vec<(u16, u32)>,
    }

    pub fn serialize<S: Serializer>(
        chunks: &BTreeMap<(i32, i32), Chunk>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let stored: Vec<Stored> = chunks
            .iter()
            .map(|(&at, chunk)| {
                let mut runs: Vec<(u16, u32)> = Vec::new();
                for &tile in &chunk.tiles {
                    match runs.last_mut() {
                        Some((t, n)) if *t == tile => *n += 1,
                        _ => runs.push((tile, 1)),
                    }
                }
                Stored { at, runs }
            })
            .collect();
        stored.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<(i32, i32), Chunk>, D::Error> {
        let stored = Vec::<Stored>::deserialize(deserializer)?;
        let mut chunks = BTreeMap::new();
        for Stored { at, runs } in stored {
            let tiles: Vec<u16> = runs
                .iter()
                .flat_map(|&(t, n)| std::iter::repeat_n(t, n as usize))
                .collect();
            if tiles.len() != (CHUNK * CHUNK) as usize {
                return Err(serde::de::Error::custom(format!(
                    "chunk ({}, {}) has {} cells, not {}",
                    at.0,
                    at.1,
                    tiles.len(),
                    CHUNK * CHUNK
                )));
            }
            chunks.insert(at, Chunk { tiles });
        }
        Ok(chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_cross_chunks_and_negative_coordinates() {
        let mut layer = TileLayer::new("ground");
        layer.set(-1, -1, 3);
        layer.set(40, 5, 4);
        assert_eq!(layer.get(-1, -1), 3);
        assert_eq!(layer.get(40, 5), 4);
        assert_eq!(layer.get(0, 0), EMPTY);
        assert_eq!(layer.chunks.len(), 2);
        layer.set(-1, -1, EMPTY);
        assert_eq!(layer.chunks.len(), 1, "an emptied chunk is dropped");
        assert_eq!(layer.bounds(), Some([40, 5, 40, 5]));
    }

    #[test]
    fn a_fill_stops_at_other_tiles_and_the_bounds() {
        let mut layer = TileLayer::new("ground");
        layer.rect((0, 0), (9, 0), 1);
        layer.rect((0, 0), (0, 9), 1);
        // An open corner bounded by walls on two sides and the bounds on the others.
        assert_eq!(layer.fill(5, 5, 2, [0, 0, 9, 9]), 81);
        assert_eq!(layer.get(9, 9), 2);
        assert_eq!(layer.get(10, 10), EMPTY);
        assert_eq!(layer.get(0, 5), 1);
    }

    #[test]
    fn a_map_round_trips_through_ron() {
        let mut map = Tilemap::new("tiles.tileset.ron");
        let mut layer = TileLayer::new("ground");
        layer.rect((-3, 2), (50, 4), 7);
        map.layers.push(layer);
        let text = ron::to_string(&map).unwrap();
        assert!(text.len() < 400, "runs keep it small: {} bytes", text.len());
        let back: Tilemap = ron::from_str(&text).unwrap();
        assert_eq!(back, map);
        assert_eq!(back.hash(), map.hash());
    }

    #[test]
    fn points_and_cells_agree() {
        let mut map = Tilemap::new("t");
        map.cell_size = [2.0, 2.0];
        assert_eq!(map.cell_at([3.0, -1.0]), (1, 0));
        assert_eq!(map.cell_at(map.cell_center(-4, 7)), (-4, 7));
    }
}
