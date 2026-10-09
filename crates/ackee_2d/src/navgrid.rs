//! A navigation grid from a tilemap's walkable cells, and paths across it.
//!
//! A cell is blocked when any of the map's navigation layers has a tile there that collides;
//! the rest of the map's bounds is walkable. Paths are A* over the eight neighbours, without
//! cutting a blocked corner, with ties broken by cell order so every machine finds the same
//! path.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::tilemap::{EMPTY, Tilemap};
use crate::tileset::{TileCollision, TileSet};

/// The cost of a straight step and a diagonal one (10 and 14: √2 to two places, in integers
/// so the search is the same everywhere).
const STRAIGHT: u32 = 10;
const DIAGONAL: u32 = 14;

/// Walkable cells over a rectangle of the map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavGrid {
    /// The cell at the grid's top-left.
    pub origin: (i32, i32),
    pub width: u32,
    pub height: u32,
    walkable: Vec<bool>,
}

impl NavGrid {
    /// A grid of `width` × `height` cells from `origin`, all walkable.
    pub fn open(origin: (i32, i32), width: u32, height: u32) -> Self {
        Self {
            origin,
            width,
            height,
            walkable: vec![true; width as usize * height as usize],
        }
    }

    /// The grid over the map's tiles (their bounds across its navigation layers, or every
    /// layer when none is marked): blocked where a navigation layer's tile collides.
    pub fn from_tilemap(map: &Tilemap, set: &TileSet) -> Self {
        let layers: Vec<_> = match map.layers.iter().any(|l| l.navigation) {
            true => map.layers.iter().filter(|l| l.navigation).collect(),
            false => map.layers.iter().collect(),
        };
        let bounds = map.layers.iter().filter_map(|l| l.bounds()).reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        });
        let Some([x0, y0, x1, y1]) = bounds else {
            return Self::open((0, 0), 0, 0);
        };
        let mut grid = Self::open((x0, y0), (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32);
        for layer in layers {
            for (x, y, tile) in layer.cells() {
                if tile != EMPTY && *set.collision(tile) != TileCollision::None {
                    grid.set_walkable(x, y, false);
                }
            }
        }
        grid
    }

    fn index(&self, x: i32, y: i32) -> Option<usize> {
        let (lx, ly) = (x - self.origin.0, y - self.origin.1);
        (lx >= 0 && ly >= 0 && (lx as u32) < self.width && (ly as u32) < self.height)
            .then(|| ly as usize * self.width as usize + lx as usize)
    }

    pub fn is_walkable(&self, x: i32, y: i32) -> bool {
        self.index(x, y).is_some_and(|i| self.walkable[i])
    }

    pub fn set_walkable(&mut self, x: i32, y: i32, walkable: bool) {
        if let Some(i) = self.index(x, y) {
            self.walkable[i] = walkable;
        }
    }

    /// How many cells are walkable.
    pub fn walkable_count(&self) -> usize {
        self.walkable.iter().filter(|&&w| w).count()
    }

    /// The shortest path from one cell to another, both ends included, or `None` when there
    /// is none (or either end is blocked).
    pub fn path(&self, from: (i32, i32), to: (i32, i32)) -> Option<Vec<(i32, i32)>> {
        let (start, goal) = (self.index(from.0, from.1)?, self.index(to.0, to.1)?);
        if !self.walkable[start] || !self.walkable[goal] {
            return None;
        }
        let w = self.width as i32;
        let at = |i: usize| (i as i32 % w + self.origin.0, i as i32 / w + self.origin.1);
        let heuristic = |i: usize| {
            let (x, y) = at(i);
            let (dx, dy) = ((x - to.0).unsigned_abs(), (y - to.1).unsigned_abs());
            STRAIGHT * dx.max(dy) + (DIAGONAL - STRAIGHT) * dx.min(dy)
        };
        let mut cost = vec![u32::MAX; self.walkable.len()];
        let mut came = vec![usize::MAX; self.walkable.len()];
        let mut open = BinaryHeap::new();
        cost[start] = 0;
        open.push(Reverse((heuristic(start), 0u32, start)));
        while let Some(Reverse((_, g, i))) = open.pop() {
            if i == goal {
                let mut path = vec![at(i)];
                let mut i = i;
                while came[i] != usize::MAX {
                    i = came[i];
                    path.push(at(i));
                }
                path.reverse();
                return Some(path);
            }
            if g > cost[i] {
                continue;
            }
            let (x, y) = at(i);
            for (dx, dy) in [
                (0, -1),
                (1, -1),
                (1, 0),
                (1, 1),
                (0, 1),
                (-1, 1),
                (-1, 0),
                (-1, -1),
            ] {
                let Some(n) = self.index(x + dx, y + dy).filter(|&n| self.walkable[n]) else {
                    continue;
                };
                let diagonal = dx != 0 && dy != 0;
                if diagonal && !(self.is_walkable(x + dx, y) && self.is_walkable(x, y + dy)) {
                    continue;
                }
                let step = if diagonal { DIAGONAL } else { STRAIGHT };
                let next = g + step;
                if next < cost[n] {
                    cost[n] = next;
                    came[n] = i;
                    open.push(Reverse((next + heuristic(n), next, n)));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_goes_around_a_wall_without_cutting_corners() {
        let mut grid = NavGrid::open((0, 0), 5, 5);
        for y in 0..4 {
            grid.set_walkable(2, y, false);
        }
        let path = grid.path((0, 0), (4, 0)).unwrap();
        assert_eq!(path.first(), Some(&(0, 0)));
        assert_eq!(path.last(), Some(&(4, 0)));
        assert!(path.iter().all(|&(x, y)| grid.is_walkable(x, y)));
        assert!(path.contains(&(2, 4)), "under the wall: {path:?}");
        for pair in path.windows(2) {
            let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
            if ax != bx && ay != by {
                assert!(
                    grid.is_walkable(bx, ay) && grid.is_walkable(ax, by),
                    "{path:?}"
                );
            }
        }
        assert_eq!(
            grid.path((0, 0), (4, 0)),
            Some(path),
            "the same path every time"
        );
    }

    #[test]
    fn a_walled_in_cell_has_no_path() {
        let mut grid = NavGrid::open((-2, -2), 5, 5);
        for (x, y) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            grid.set_walkable(x, y, false);
        }
        assert_eq!(grid.path((0, 0), (2, 2)), None);
    }
}
