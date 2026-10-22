//! Breaking at run time: damage strains the connections near where it lands, a connection
//! strained past its limit breaks, and the pieces still joined to each other form islands.
//! Each island is one rigid body. The engine keeps the island holding an anchor (or the
//! first island) as the original body and gives every other island a body of its own.
//!
//! Everything here is in index order and plain arithmetic, so the same damage breaks the
//! same connections on every machine and every thread count.

use serde::{Deserialize, Serialize};

use crate::fracture::GeometryCollection;

/// How broken a collection is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FractureState {
    /// Each connection's damage so far.
    pub damage: Vec<f32>,
    pub broken: Vec<bool>,
    /// Pieces held in place, for a wall standing on the ground.
    pub anchored: Vec<bool>,
}

impl FractureState {
    /// Whole. A collection that is `anchored` holds the pieces at its bottom in place.
    pub fn new(collection: &GeometryCollection, anchored: bool) -> Self {
        let lowest = collection
            .pieces
            .iter()
            .flat_map(|p| p.positions.iter())
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min);
        let height = collection
            .pieces
            .iter()
            .flat_map(|p| p.positions.iter())
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max)
            - lowest;
        let reach = height.max(1e-3) * 0.02;
        Self {
            damage: vec![0.0; collection.connections.len()],
            broken: vec![false; collection.connections.len()],
            anchored: collection
                .pieces
                .iter()
                .map(|p| anchored && p.positions.iter().any(|v| v[1] <= lowest + reach))
                .collect(),
        }
    }

    pub fn broken_count(&self) -> usize {
        self.broken.iter().filter(|b| **b).count()
    }

    /// Strains the connections within `radius` of `point` (in the collection's space) by up
    /// to `amount`, less with distance. Returns the connections it broke, in index order.
    pub fn damage_at(
        &mut self,
        collection: &GeometryCollection,
        point: [f32; 3],
        radius: f32,
        amount: f32,
    ) -> Vec<u32> {
        if amount.is_nan() || amount <= 0.0 || radius.is_nan() || radius <= 0.0 {
            return Vec::new();
        }
        let mut broke = Vec::new();
        for (i, c) in collection.connections.iter().enumerate() {
            if self.broken[i] {
                continue;
            }
            let d = ((c.point[0] - point[0]).powi(2)
                + (c.point[1] - point[1]).powi(2)
                + (c.point[2] - point[2]).powi(2))
            .sqrt();
            if d >= radius {
                continue;
            }
            self.damage[i] += amount * (1.0 - d / radius);
            if self.damage[i] >= c.strain_limit {
                self.broken[i] = true;
                broke.push(i as u32);
            }
        }
        broke
    }

    /// Strains one connection by `amount`. Whether it broke now.
    pub fn strain_connection(
        &mut self,
        collection: &GeometryCollection,
        connection: usize,
        amount: f32,
    ) -> bool {
        let (Some(c), Some(broken)) = (
            collection.connections.get(connection),
            self.broken.get(connection).copied(),
        ) else {
            return false;
        };
        if broken || amount.is_nan() || amount <= 0.0 {
            return false;
        }
        self.damage[connection] += amount;
        if self.damage[connection] >= c.strain_limit {
            self.broken[connection] = true;
            return true;
        }
        false
    }

    /// Breaks connections by index, as a server said (in any order; unknown ones are skipped).
    pub fn break_connections(&mut self, connections: &[u32]) -> bool {
        let mut changed = false;
        for &c in connections {
            if let Some(b) = self.broken.get_mut(c as usize)
                && !*b
            {
                *b = true;
                changed = true;
            }
        }
        changed
    }

    /// The broken connections' indices, ascending.
    pub fn broken_list(&self) -> Vec<u32> {
        (0..self.broken.len() as u32)
            .filter(|&i| self.broken[i as usize])
            .collect()
    }

    /// The pieces still joined to each other, each island's pieces ascending, the islands in
    /// the order of their first piece.
    pub fn islands(&self, collection: &GeometryCollection) -> Vec<Vec<u32>> {
        let n = collection.pieces.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(parent: &mut [usize], mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        for (i, c) in collection.connections.iter().enumerate() {
            if self.broken[i] {
                continue;
            }
            let (a, b) = (
                find(&mut parent, c.a as usize),
                find(&mut parent, c.b as usize),
            );
            if a != b {
                // The smaller root wins, so the result does not depend on the order of unions.
                let (lo, hi) = (a.min(b), a.max(b));
                parent[hi] = lo;
            }
        }
        let mut islands: Vec<Vec<u32>> = Vec::new();
        let mut index_of_root = vec![usize::MAX; n];
        for piece in 0..n {
            let root = find(&mut parent, piece);
            if index_of_root[root] == usize::MAX {
                index_of_root[root] = islands.len();
                islands.push(Vec::new());
            }
            islands[index_of_root[root]].push(piece as u32);
        }
        islands
    }

    /// Whether an island holds an anchored piece.
    pub fn anchored_island(&self, island: &[u32]) -> bool {
        island
            .iter()
            .any(|&p| self.anchored.get(p as usize).copied().unwrap_or(false))
    }

    /// A hash of the state, to the bit.
    pub fn hash(&self) -> u64 {
        let mut h = crate::math::Fnv::default();
        for (d, b) in self.damage.iter().zip(&self.broken) {
            h.f32(*d);
            h.word(u64::from(*b));
        }
        h.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fracture::{FractureSettings, Pattern, cuboid, fracture};

    fn wall() -> GeometryCollection {
        fracture(
            &cuboid([2.0, 1.5, 0.15]),
            &FractureSettings {
                pattern: Pattern::Voronoi { pieces: 16 },
                seed: 5,
                strength: 50.0,
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn a_blow_breaks_what_is_near_it_and_islands_follow() {
        let wall = wall();
        let mut state = FractureState::new(&wall, true);
        assert_eq!(state.islands(&wall).len(), 1, "whole");
        assert!(state.anchored.iter().any(|a| *a) && !state.anchored.iter().all(|a| *a));
        // A tap breaks nothing.
        assert!(state.damage_at(&wall, [0.0, 0.0, 0.0], 0.5, 1.0).is_empty());
        // A hard blow at the top breaks some, and the same blow on a copy breaks the same.
        let mut copy = state.clone();
        let broke = state.damage_at(&wall, [0.0, 1.2, 0.0], 1.5, 400.0);
        assert!(!broke.is_empty());
        assert_eq!(copy.damage_at(&wall, [0.0, 1.2, 0.0], 1.5, 400.0), broke);
        assert_eq!(copy.hash(), state.hash());
        let islands = state.islands(&wall);
        assert!(islands.len() > 1, "{islands:?}");
        let pieces: usize = islands.iter().map(Vec::len).sum();
        assert_eq!(pieces, wall.pieces.len());
        // Breaking by index, as a client does, gives the same islands.
        let mut client = FractureState::new(&wall, true);
        client.break_connections(&state.broken_list());
        assert_eq!(client.islands(&wall), islands);
    }
}
