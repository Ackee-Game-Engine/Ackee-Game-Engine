//! Water that finds its own outline (ABI 1.61): the ground a body lies on, as the heights of a
//! grid, so its shore is wherever the ground rises through its level. Raising or lowering the
//! level moves the shore with no new shape. And [`DryMask`], ground an ocean stays off.

use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A value many copies of a body share. Equal at once where it is the same one.
#[derive(Debug, Default)]
pub struct Shared<T>(Arc<T>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: Serialize> Serialize for Shared<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::from)
    }
}

impl<T> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        self.is(other) || *self.0 == *other.0
    }
}

impl<T> Shared<T> {
    /// Whether both are the same one, not merely equal.
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Edge metres to a metre of height, as [`BedGrid::edge`] tells them: a bank of one in two.
const BANK: f32 = 2.0;

/// The ground under a body, at the corners of a grid in the body's space. Infinite where the
/// body does not reach however low the ground is there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BedGrid {
    /// Where the first corner is.
    pub min: [f32; 2],
    /// Metres between corners.
    pub cell: f32,
    /// Corners along X and Z.
    pub size: [u32; 2],
    /// Heights in rows of Z then X.
    pub bed: Vec<f32>,
}

impl BedGrid {
    pub fn at(&self, i: u32, j: u32) -> f32 {
        if i < self.size[0] && j < self.size[1] {
            self.bed[(j * self.size[0] + i) as usize]
        } else {
            f32::INFINITY
        }
    }

    /// The ground at a point, split into triangles as the terrain is; infinite off the grid.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let (u, v) = ((x - self.min[0]) / self.cell, (z - self.min[1]) / self.cell);
        if !(u >= 0.0 && v >= 0.0) {
            return f32::INFINITY;
        }
        let (i, j) = (u as u32, v as u32);
        let (u, v) = (u - i as f32, v - j as f32);
        // A corner with no weight must not count: infinity times nothing is not a number.
        let weigh = |corners: [(f32, f32); 3]| {
            corners
                .iter()
                .filter(|(w, _)| *w > 1e-6)
                .map(|(w, h)| w * h)
                .sum::<f32>()
        };
        if u + v <= 1.0 {
            weigh([
                (1.0 - u - v, self.at(i, j)),
                (u, self.at(i + 1, j)),
                (v, self.at(i, j + 1)),
            ])
        } else {
            weigh([
                (u + v - 1.0, self.at(i + 1, j + 1)),
                (1.0 - u, self.at(i, j + 1)),
                (1.0 - v, self.at(i + 1, j)),
            ])
        }
    }

    /// About how far into water standing at `level` a point is, negative on the bank.
    pub fn edge(&self, x: f32, z: f32, level: f32) -> f32 {
        ((level - self.height(x, z)) * BANK).clamp(-1e6, 1e6)
    }

    pub fn max(&self) -> [f32; 2] {
        [0, 1].map(|a| self.min[a] + self.cell * self.size[a].saturating_sub(1) as f32)
    }

    /// The nearest corner under water standing at `level`, looking at every few.
    pub fn nearest_wet(&self, x: f32, z: f32, level: f32) -> Option<[f32; 2]> {
        let step = (self.size[0].max(self.size[1]) / 96).max(1);
        let mut best: Option<([f32; 2], f32)> = None;
        for j in (0..self.size[1]).step_by(step as usize) {
            for i in (0..self.size[0]).step_by(step as usize) {
                if self.at(i, j) >= level {
                    continue;
                }
                let p = [
                    self.min[0] + i as f32 * self.cell,
                    self.min[1] + j as f32 * self.cell,
                ];
                let d = (p[0] - x) * (p[0] - x) + (p[1] - z) * (p[1] - z);
                if best.is_none_or(|(_, b)| d < b) {
                    best = Some((p, d));
                }
            }
        }
        best.map(|(p, _)| p)
    }
}

/// Cells along a tile of a [`DryMask`], and the metres a cell spans.
const TILE: i32 = 64;
pub const DRY_CELL: f32 = 1.0;

/// Ground an ocean stays off though it is below its level: metre cells in the ocean's space.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DryMask {
    tiles: BTreeMap<(i32, i32), [u64; TILE as usize]>,
}

/// A [`DryMask`] as an image: one byte a cell, 255 where it is dry.
#[derive(Debug, Clone, PartialEq)]
pub struct DryImage {
    pub min: [f32; 2],
    pub cell: f32,
    pub size: [u32; 2],
    pub dry: Vec<u8>,
}

impl DryMask {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Its cells, in no order.
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.tiles.iter().flat_map(|(&(i, j), rows)| {
            rows.iter().enumerate().flat_map(move |(row, bits)| {
                (0..TILE)
                    .filter(move |column| bits >> column & 1 == 1)
                    .map(move |column| (i * TILE + column, j * TILE + row as i32))
            })
        })
    }

    /// The mask of these cells.
    pub fn of_cells(cells: impl IntoIterator<Item = (i32, i32)>) -> Self {
        let mut mask = Self::default();
        for (i, j) in cells {
            let rows = mask
                .tiles
                .entry((i.div_euclid(TILE), j.div_euclid(TILE)))
                .or_insert([0; TILE as usize]);
            rows[j.rem_euclid(TILE) as usize] |= 1 << i.rem_euclid(TILE);
        }
        mask
    }

    pub fn contains(&self, x: f32, z: f32) -> bool {
        self.get(
            libm::floorf(x / DRY_CELL) as i32,
            libm::floorf(z / DRY_CELL) as i32,
        )
    }

    fn get(&self, i: i32, j: i32) -> bool {
        self.tiles
            .get(&(i.div_euclid(TILE), j.div_euclid(TILE)))
            .is_some_and(|rows| rows[j.rem_euclid(TILE) as usize] >> i.rem_euclid(TILE) & 1 == 1)
    }

    /// Marks (or, with `dry` false, clears) every cell within `reach` metres of a path. Whether
    /// any changed.
    pub fn stroke(&mut self, path: &[[f32; 2]], reach: f32, dry: bool) -> bool {
        let mut changed = false;
        let mut segment = |a: [f32; 2], b: [f32; 2]| {
            let cell = |v: f32| libm::floorf(v / DRY_CELL) as i32;
            let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
            let length = dx * dx + dz * dz;
            for j in cell(a[1].min(b[1]) - reach)..=cell(a[1].max(b[1]) + reach) {
                for i in cell(a[0].min(b[0]) - reach)..=cell(a[0].max(b[0]) + reach) {
                    let (x, z) = ((i as f32 + 0.5) * DRY_CELL, (j as f32 + 0.5) * DRY_CELL);
                    let t = if length > 0.0 {
                        (((x - a[0]) * dx + (z - a[1]) * dz) / length).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let (ox, oz) = (x - a[0] - dx * t, z - a[1] - dz * t);
                    if ox * ox + oz * oz > reach * reach || self.get(i, j) == dry {
                        continue;
                    }
                    let rows = self
                        .tiles
                        .entry((i.div_euclid(TILE), j.div_euclid(TILE)))
                        .or_insert([0; TILE as usize]);
                    rows[j.rem_euclid(TILE) as usize] ^= 1 << i.rem_euclid(TILE);
                    changed = true;
                }
            }
        };
        match path {
            [] => {}
            [only] => segment(*only, *only),
            _ => path.windows(2).for_each(|w| segment(w[0], w[1])),
        }
        self.tiles
            .retain(|_, rows| rows.iter().any(|row| *row != 0));
        changed
    }

    /// The mask as an image no more than `most` cells to a side, its cells as coarse as that
    /// takes; `None` when nothing is dry.
    pub fn image(&self, most: u32) -> Option<DryImage> {
        let (mut lo, mut hi) = ([i32::MAX; 2], [i32::MIN; 2]);
        for (i, j) in self.tiles.keys() {
            lo = [lo[0].min(*i), lo[1].min(*j)];
            hi = [hi[0].max(*i), hi[1].max(*j)];
        }
        if self.tiles.is_empty() {
            return None;
        }
        // A cell of wet all round, so what is read past the edge is not dry.
        let first = lo.map(|t| t * TILE - 1);
        let across = [0, 1].map(|a| ((hi[a] - lo[a] + 1) * TILE + 2) as u32);
        let mut coarse = 1;
        while across[0].max(across[1]).div_ceil(coarse) > most {
            coarse *= 2;
        }
        let size = across.map(|n| n.div_ceil(coarse));
        let mut dry = vec![0u8; (size[0] * size[1]) as usize];
        for (v, row) in dry.chunks_mut(size[0] as usize).enumerate() {
            for (u, out) in row.iter_mut().enumerate() {
                let mid = coarse as i32 / 2;
                let i = first[0] + u as i32 * coarse as i32 + mid;
                let j = first[1] + v as i32 * coarse as i32 + mid;
                *out = if self.get(i, j) { 255 } else { 0 };
            }
        }
        Some(DryImage {
            min: first.map(|c| c as f32 * DRY_CELL),
            cell: coarse as f32 * DRY_CELL,
            size,
            dry,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bed_is_read_between_its_corners_and_ends_where_it_is_unknown() {
        let grid = BedGrid {
            min: [10.0, 20.0],
            cell: 2.0,
            size: [3, 2],
            bed: vec![0.0, 2.0, f32::INFINITY, 0.0, 2.0, 4.0],
        };
        assert_eq!(grid.height(11.0, 20.0), 1.0);
        assert_eq!(grid.height(10.0, 20.0), 0.0);
        // On a corner beside the unknown one, and into the cell it is in.
        assert_eq!(grid.height(12.0, 20.0), 2.0);
        assert_eq!(grid.height(13.0, 20.2), f32::INFINITY);
        assert_eq!(grid.height(9.0, 20.0), f32::INFINITY);
        assert!(grid.edge(10.5, 20.0, 1.0) > 0.0 && grid.edge(11.5, 20.0, 1.0) < 0.0);
        assert_eq!(grid.nearest_wet(0.0, 21.0, 1.0), Some([10.0, 20.0]));
        assert_eq!(grid.nearest_wet(0.0, 21.0, -1.0), None);
    }

    #[test]
    fn a_stroke_dries_a_path_and_clearing_it_leaves_nothing() {
        let mut mask = DryMask::default();
        let path = [[-100.0, 3.0], [70.0, 3.0]];
        assert!(mask.stroke(&path, 5.0, true));
        assert!(!mask.stroke(&path, 5.0, true), "already dry");
        assert!(mask.contains(-63.9, 7.0) && mask.contains(64.1, 0.0));
        assert!(!mask.contains(0.0, 9.5) && !mask.contains(-120.0, 3.0));
        for most in [1024, 64] {
            let image = mask.image(most).unwrap();
            assert!(image.size.iter().all(|n| *n <= most));
            let read = |x: f32, z: f32| {
                let i = ((x - image.min[0]) / image.cell) as u32;
                let j = ((z - image.min[1]) / image.cell) as u32;
                image.dry[(j * image.size[0] + i) as usize]
            };
            assert_eq!((read(0.0, 3.0), read(0.0, 30.0)), (255, 0));
        }
        assert!(mask.stroke(&path, 7.0, false));
        assert!(mask.is_empty() && mask.image(64).is_none());
    }
}
