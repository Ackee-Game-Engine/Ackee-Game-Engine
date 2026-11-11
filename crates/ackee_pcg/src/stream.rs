//! Generation at run time (Phase 79d): which cells to make and drop, within a budget.
//!
//! A runtime volume makes the cells it wants, nearest first, at most `budget` a frame, and drops
//! the cells it no longer wants. Which cells it wants comes through one small trait,
//! [`CellSource`]: today [`Around`] (every cell within a radius of the game's streaming sources,
//! Phases 43 and 55); Phase 77's world-partition streaming cells are to be another source, and
//! nothing else here changes when they come. A cell's contents depend only on the graph, the
//! seed and the cell ([`crate::eval`]), so a server and its clients that make the same cell make
//! the same bytes, whichever frame each makes it on.

use std::collections::{BTreeMap, BTreeSet};

use crate::eval::{Aabb, cells_in};

/// Where cells are wanted.
pub trait CellSource {
    /// The cells wanted, in the order they should be made (nearest first).
    fn wanted(&self, cell: f32) -> Vec<(i32, i32)>;
}

/// The cells within `radius` metres (across the ground) of any source, inside `bounds`.
#[derive(Debug, Clone, PartialEq)]
pub struct Around {
    pub sources: Vec<[f32; 3]>,
    pub radius: f32,
    pub bounds: Option<Aabb>,
}

/// How far a point is from a cell's square, across the ground.
fn distance_to_cell(cell: f32, c: (i32, i32), x: f32, z: f32) -> f32 {
    let (x0, z0) = (c.0 as f32 * cell, c.1 as f32 * cell);
    let dx = (x0 - x).max(0.0).max(x - (x0 + cell));
    let dz = (z0 - z).max(0.0).max(z - (z0 + cell));
    (dx * dx + dz * dz).sqrt()
}

impl CellSource for Around {
    fn wanted(&self, cell: f32) -> Vec<(i32, i32)> {
        let mut near: BTreeMap<(i32, i32), f32> = BTreeMap::new();
        for s in &self.sources {
            let mut area = [
                s[0] - self.radius,
                s[2] - self.radius,
                s[0] + self.radius,
                s[2] + self.radius,
            ];
            if let Some([min, max]) = self.bounds {
                area = [
                    area[0].max(min[0]),
                    area[1].max(min[2]),
                    area[2].min(max[0]),
                    area[3].min(max[2]),
                ];
                if area[0] > area[2] || area[1] > area[3] {
                    continue;
                }
            }
            for c in cells_in(cell, area) {
                let d = distance_to_cell(cell, c, s[0], s[2]);
                if d <= self.radius {
                    let best = near.entry(c).or_insert(d);
                    *best = best.min(d);
                }
            }
        }
        let mut cells: Vec<((i32, i32), f32)> = near.into_iter().collect();
        cells.sort_by(|a, b| {
            a.1.total_cmp(&b.1)
                .then((a.0.1, a.0.0).cmp(&(b.0.1, b.0.0)))
        });
        cells.into_iter().map(|(c, _)| c).collect()
    }
}

/// What to do this frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Cells to make now, nearest first, at most the budget.
    pub make: Vec<(i32, i32)>,
    /// Cells made earlier and no longer wanted.
    pub drop: Vec<(i32, i32)>,
    /// Cells wanted and waiting for a later frame's budget.
    pub waiting: usize,
}

/// The cells to make and drop, given what is made already (`have`).
pub fn plan(wanted: &[(i32, i32)], have: &BTreeSet<(i32, i32)>, budget: usize) -> Plan {
    let want: BTreeSet<(i32, i32)> = wanted.iter().copied().collect();
    let missing: Vec<(i32, i32)> = wanted
        .iter()
        .copied()
        .filter(|c| !have.contains(c))
        .collect();
    let make: Vec<(i32, i32)> = missing.iter().copied().take(budget.max(1)).collect();
    Plan {
        waiting: missing.len() - make.len(),
        make,
        drop: have.iter().copied().filter(|c| !want.contains(c)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_wanted_nearest_first_and_made_within_the_budget() {
        let around = Around {
            sources: vec![[10.0, 0.0, 10.0]],
            radius: 40.0,
            bounds: None,
        };
        let wanted = around.wanted(32.0);
        assert_eq!(wanted[0], (0, 0));
        assert!(wanted.contains(&(-1, -1)) && wanted.contains(&(1, 1)));
        assert!(!wanted.contains(&(2, 2)), "{wanted:?}");
        let mut have = BTreeSet::new();
        let mut frames = 0;
        loop {
            let step = plan(&wanted, &have, 2);
            assert!(step.make.len() <= 2);
            if step.make.is_empty() {
                break;
            }
            have.extend(step.make);
            frames += 1;
        }
        assert_eq!(have.len(), wanted.len());
        assert_eq!(frames, wanted.len().div_ceil(2));
        // Walking away drops what is behind.
        let away = Around {
            sources: vec![[500.0, 0.0, 10.0]],
            ..around
        };
        let step = plan(&away.wanted(32.0), &have, 2);
        assert_eq!(step.drop.len(), have.len());
    }
}
