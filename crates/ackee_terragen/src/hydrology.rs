//! Hydrology (Phase 51b): where water gathers.
//!
//! Water is routed over the whole terrain at once, never a tile at a time: a river at one end
//! of a valley gathers what fell at the other. [`Drainage::of`] fills the field's pits by
//! priority flood (Barnes, Lehman and Mulla 2014), raising each flat or pit sample to the
//! smallest float above the sample it was reached from, so every sample drains to the edge.
//! It then routes each sample's rain to its steepest lower neighbour (D8), highest sample
//! first, summing what passes through. [`flow_accumulation`] log-scales the sums to 0..1 by the
//! most any sample of the field gathers, so a threshold of 0.8 picks the larger rivers whatever
//! the terrain's size.
//!
//! Everything is sequential and in a fixed order (the flood's queue breaks ties by index), so
//! the same field gives the same bits on every machine and at any thread count.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::field::Field;

const NEIGHBOURS: [(i64, i64); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// A sample waiting in the flood's queue: lowest first, then by index.
#[derive(Debug, Clone, Copy)]
struct Queued {
    level: f32,
    index: u32,
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    // Reversed, so the max-heap gives the lowest sample (then the lowest index) first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .level
            .total_cmp(&self.level)
            .then(other.index.cmp(&self.index))
    }
}

/// How water drains over a field: the filled surface, the order samples were reached in
/// (lowest first) and where each sample sends its water.
#[derive(Debug, Clone)]
pub struct Drainage {
    pub width: usize,
    pub height: usize,
    /// The surface with every pit filled, each flat sloping gently towards its way out.
    pub filled: Vec<f32>,
    /// Samples in the order the flood reached them: every sample after the one it drains to.
    pub order: Vec<u32>,
    /// The neighbour each sample drains to (`u32::MAX` for the edge's outlets).
    pub receiver: Vec<u32>,
}

impl Drainage {
    pub fn of(height: &Field) -> Self {
        let (w, h) = (height.width, height.height);
        let n = w * h;
        let mut filled = vec![0.0f32; n];
        let mut seen = vec![false; n];
        let mut queue = BinaryHeap::with_capacity(2 * (w + h));
        let mut order = Vec::with_capacity(n);
        for z in 0..h {
            for x in 0..w {
                if x == 0 || z == 0 || x + 1 == w || z + 1 == h {
                    let i = z * w + x;
                    filled[i] = height.data[i];
                    seen[i] = true;
                    queue.push(Queued {
                        level: filled[i],
                        index: i as u32,
                    });
                }
            }
        }
        while let Some(Queued { level, index }) = queue.pop() {
            order.push(index);
            let (x, z) = ((index as usize % w) as i64, (index as usize / w) as i64);
            for (dx, dz) in NEIGHBOURS {
                let (nx, nz) = (x + dx, z + dz);
                if nx < 0 || nz < 0 || nx >= w as i64 || nz >= h as i64 {
                    continue;
                }
                let j = nz as usize * w + nx as usize;
                if seen[j] {
                    continue;
                }
                seen[j] = true;
                // A sample no higher than the one that reached it is raised just above it, so
                // the way out always runs downhill.
                filled[j] = height.data[j].max(level.next_up());
                queue.push(Queued {
                    level: filled[j],
                    index: j as u32,
                });
            }
        }
        // Steepest descent on the filled surface: every sample the flood reached from a lower
        // one has a lower neighbour.
        let mut receiver = vec![u32::MAX; n];
        for (i, out) in receiver.iter_mut().enumerate() {
            let (x, z) = ((i % w) as i64, (i / w) as i64);
            let here = filled[i];
            let mut steepest = 0.0f32;
            for (dx, dz) in NEIGHBOURS {
                let (nx, nz) = (x + dx, z + dz);
                if nx < 0 || nz < 0 || nx >= w as i64 || nz >= h as i64 {
                    continue;
                }
                let j = nz as usize * w + nx as usize;
                let distance = if dx != 0 && dz != 0 {
                    std::f32::consts::SQRT_2
                } else {
                    1.0
                };
                let drop = (here - filled[j]) / distance;
                if drop > steepest {
                    steepest = drop;
                    *out = j as u32;
                }
            }
        }
        Self {
            width: w,
            height: h,
            filled,
            order,
            receiver,
        }
    }

    /// The samples' rain gathered downhill: each starts with one and passes all it holds to
    /// its receiver, highest first.
    pub fn accumulate(&self) -> Vec<f32> {
        let mut flow = vec![1.0f32; self.width * self.height];
        for &i in self.order.iter().rev() {
            let j = self.receiver[i as usize];
            if j != u32::MAX {
                flow[j as usize] += flow[i as usize];
            }
        }
        flow
    }
}

/// The field with its pits filled, each by the least slope that lets water out.
pub fn fill_pits(height: &Field) -> Field {
    Field {
        data: Drainage::of(height).filled,
        ..height.clone()
    }
}

/// How much water passes each sample, log-scaled to 0..1 by the most any sample of the field
/// gathers. `cell` is how many of the terrain's samples one sample of the field stands for (a
/// field taken every second sample stands for four), so a coarser field gives the same values.
pub fn flow_accumulation_scaled(height: &Field, cell: f32) -> Field {
    let flow = Drainage::of(height).accumulate();
    let most = crate::math::ln(flow.iter().copied().fold(1.0f32, f32::max) * cell).max(1e-6);
    Field {
        data: flow
            .iter()
            .map(|&f| (crate::math::ln(f * cell) / most).max(0.0))
            .collect(),
        ..height.clone()
    }
}

/// How much water passes each sample of the field, log-scaled to 0..1.
pub fn flow_accumulation(height: &Field) -> Field {
    flow_accumulation_scaled(height, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valley_gathers_its_water() {
        // A V-shaped valley sloping down along +Z: the floor carries the most.
        let field = Field::from_fn((0, 0), 33, 33, |x, z| {
            (x as f32 - 16.0).abs() * 0.01 + (32 - z) as f32 * 0.001
        });
        let flow = flow_accumulation(&field);
        assert!(flow.get(16, 31) > 0.9, "{}", flow.get(16, 31));
        assert!(flow.get(2, 16) < 0.2);
    }

    #[test]
    fn filled_pits_drain() {
        let mut field = Field::new((0, 0), 9, 9, 1.0);
        field.set(4, 4, 0.0);
        let drainage = Drainage::of(&field);
        assert!(drainage.filled[4 * 9 + 4] > 1.0);
        // Every sample but the edge's outlets sends its water to a strictly lower neighbour.
        for (i, &j) in drainage.receiver.iter().enumerate() {
            if j != u32::MAX {
                assert!(drainage.filled[j as usize] < drainage.filled[i]);
            }
        }
        let inner = (1..8).flat_map(|z| (1..8).map(move |x| z * 9 + x));
        assert!(inner.into_iter().all(|i| drainage.receiver[i] != u32::MAX));
        // All the rain leaves the field: 81 samples' worth reach the outlets.
        let flow = drainage.accumulate();
        let out: f32 = (0..81)
            .filter(|&i| drainage.receiver[i] == u32::MAX)
            .map(|i| flow[i])
            .sum();
        assert_eq!(out, 81.0);
    }

    #[test]
    fn a_coarser_field_gives_the_same_scale() {
        let fine = Field::from_fn((0, 0), 65, 65, |x, z| {
            (x as f32 - 32.0).abs() * 0.01 + (64 - z) as f32 * 0.001
        });
        let coarse = Field::from_fn((0, 0), 33, 33, |x, z| {
            fine.get(2 * x as usize, 2 * z as usize)
        });
        let (a, b) = (
            flow_accumulation(&fine),
            flow_accumulation_scaled(&coarse, 4.0),
        );
        // The valley floor's outlet is the most of each, so both read one there.
        assert!((a.get(32, 64) - b.get(16, 32)).abs() < 0.05);
        // Half way up the floor they agree to within a few hundredths.
        assert!(
            (a.get(32, 32) - b.get(16, 16)).abs() < 0.06,
            "{} {}",
            a.get(32, 32),
            b.get(16, 16)
        );
    }
}
