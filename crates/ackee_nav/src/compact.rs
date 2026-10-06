//! The compact heightfield: the open space above every walkable span, with links to the open
//! spans beside it that an agent can step to.
//!
//! Here the voxels stop being solid and start being floor. Each walkable span becomes an open
//! span whose floor is the solid span's top and whose ceiling is the next solid span's bottom;
//! two open spans in neighbouring columns are connected when the step between their floors is
//! within the agent's step height and the space they share is tall enough for it. Erosion by
//! the agent's radius, painting by area volumes and the distance field the regions are grown
//! from all work on this structure.

use glam::Vec3;

use crate::config::{AREA_NULL, AreaVolume};
use crate::heightfield::Heightfield;

/// No neighbour in that direction.
pub const NOT_CONNECTED: u8 = 0xff;
/// X offsets of the four directions: -x, +z, +x, -z.
pub const DX: [i32; 4] = [-1, 0, 1, 0];
/// Z offsets of the four directions.
pub const DZ: [i32; 4] = [0, 1, 0, -1];

/// One open span: a floor and how much room is above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSpan {
    /// The floor, in cells.
    pub y: u16,
    /// The room above the floor, in cells (capped).
    pub h: u16,
    /// Per direction, the index of the neighbour within its column, or [`NOT_CONNECTED`].
    pub con: [u8; 4],
}

/// The open spans of a tile, column by column.
#[derive(Debug, Clone)]
pub struct CompactHeightfield {
    /// Columns along x.
    pub width: i32,
    /// Columns along z.
    pub depth: i32,
    /// The corner with the lowest coordinates.
    pub bmin: Vec3,
    /// A cell's width and depth.
    pub cs: f32,
    /// A cell's height.
    pub ch: f32,
    /// Cells of border around the tile proper.
    pub border: i32,
    /// The agent's clearance, in cells.
    pub walkable_height: i32,
    /// The agent's step, in cells.
    pub walkable_climb: i32,
    /// For each column, the index of its first span and how many it has.
    pub cells: Vec<(u32, u8)>,
    /// Every open span, column by column.
    pub spans: Vec<OpenSpan>,
    /// The column each span is in.
    pub span_cell: Vec<u32>,
    /// Each span's area.
    pub areas: Vec<u8>,
    /// Each span's distance to the nearest boundary (filled by [`Self::build_distance_field`]).
    pub dist: Vec<u16>,
    /// The largest distance.
    pub max_dist: u16,
}

impl CompactHeightfield {
    /// Builds the open spans over every walkable solid span of `hf`.
    pub fn build(hf: &Heightfield, walkable_height: i32, walkable_climb: i32, border: i32) -> Self {
        let mut chf = Self {
            width: hf.width,
            depth: hf.depth,
            bmin: hf.bmin,
            cs: hf.cs,
            ch: hf.ch,
            border,
            walkable_height,
            walkable_climb,
            cells: Vec::with_capacity((hf.width * hf.depth) as usize),
            spans: Vec::new(),
            span_cell: Vec::new(),
            areas: Vec::new(),
            dist: Vec::new(),
            max_dist: 0,
        };
        for z in 0..hf.depth {
            for x in 0..hf.width {
                let first = chf.spans.len() as u32;
                let mut count = 0u8;
                let mut column = hf.column(x, z).peekable();
                while let Some(s) = column.next() {
                    if s.area == AREA_NULL {
                        continue;
                    }
                    let top = column.peek().map(|n| n.smin).unwrap_or(0xffff);
                    if count == u8::MAX - 1 {
                        break;
                    }
                    chf.spans.push(OpenSpan {
                        y: s.smax.min(0xffff) as u16,
                        h: top.saturating_sub(s.smax).min(0xffff) as u16,
                        con: [NOT_CONNECTED; 4],
                    });
                    chf.span_cell.push((x + z * hf.width) as u32);
                    chf.areas.push(s.area);
                    count += 1;
                }
                chf.cells.push((first, count));
            }
        }
        // Connections.
        for z in 0..chf.depth {
            for x in 0..chf.width {
                let (first, count) = chf.cells[(x + z * chf.width) as usize];
                for i in first..first + count as u32 {
                    let s = chf.spans[i as usize];
                    for d in 0..4 {
                        let nx = x + DX[d];
                        let nz = z + DZ[d];
                        if nx < 0 || nz < 0 || nx >= chf.width || nz >= chf.depth {
                            continue;
                        }
                        let (nfirst, ncount) = chf.cells[(nx + nz * chf.width) as usize];
                        for k in 0..ncount as u32 {
                            let ns = chf.spans[(nfirst + k) as usize];
                            let bot = s.y.max(ns.y) as i32;
                            let top = (s.y as i32 + s.h as i32).min(ns.y as i32 + ns.h as i32);
                            if top - bot >= walkable_height
                                && (ns.y as i32 - s.y as i32).abs() <= walkable_climb
                            {
                                chf.spans[i as usize].con[d] = k as u8;
                                break;
                            }
                        }
                    }
                }
            }
        }
        chf
    }

    /// The neighbour of span `i` (in column `(x, z)`) in direction `d`, if connected.
    #[inline]
    pub fn neighbour(&self, x: i32, z: i32, i: usize, d: usize) -> Option<(i32, i32, usize)> {
        let k = self.spans[i].con[d];
        if k == NOT_CONNECTED {
            return None;
        }
        let nx = x + DX[d];
        let nz = z + DZ[d];
        let (first, _) = self.cells[(nx + nz * self.width) as usize];
        Some((nx, nz, first as usize + k as usize))
    }

    /// The column coordinates of span `i`.
    #[inline]
    pub fn coords(&self, i: usize) -> (i32, i32) {
        let c = self.span_cell[i] as i32;
        (c % self.width, c / self.width)
    }

    /// The span indices of a column.
    #[inline]
    pub fn column(&self, x: i32, z: i32) -> std::ops::Range<usize> {
        let (first, count) = self.cells[(x + z * self.width) as usize];
        first as usize..first as usize + count as usize
    }

    /// Chamfer distances (2 across, 3 diagonally) from every span to the nearest span that
    /// `boundary` says is on the edge.
    fn chamfer(&self, boundary: impl Fn(usize) -> bool) -> Vec<u16> {
        let n = self.spans.len();
        let mut dist = vec![0xffffu16; n];
        for (i, d) in dist.iter_mut().enumerate() {
            if boundary(i) {
                *d = 0;
            }
        }
        // Pass 1: from the -x, -z side.
        for z in 0..self.depth {
            for x in 0..self.width {
                for i in self.column(x, z) {
                    // -x (dir 0), and its -z (dir 3) diagonal.
                    if let Some((ax, az, ai)) = self.neighbour(x, z, i, 0) {
                        dist[i] = dist[i].min(dist[ai].saturating_add(2));
                        if let Some((_, _, bi)) = self.neighbour(ax, az, ai, 3) {
                            dist[i] = dist[i].min(dist[bi].saturating_add(3));
                        }
                    }
                    // -z (dir 3), and its +x (dir 2) diagonal.
                    if let Some((ax, az, ai)) = self.neighbour(x, z, i, 3) {
                        dist[i] = dist[i].min(dist[ai].saturating_add(2));
                        if let Some((_, _, bi)) = self.neighbour(ax, az, ai, 2) {
                            dist[i] = dist[i].min(dist[bi].saturating_add(3));
                        }
                    }
                }
            }
        }
        // Pass 2: from the +x, +z side.
        for z in (0..self.depth).rev() {
            for x in (0..self.width).rev() {
                for i in self.column(x, z) {
                    // +x (dir 2), and its +z (dir 1) diagonal.
                    if let Some((ax, az, ai)) = self.neighbour(x, z, i, 2) {
                        dist[i] = dist[i].min(dist[ai].saturating_add(2));
                        if let Some((_, _, bi)) = self.neighbour(ax, az, ai, 1) {
                            dist[i] = dist[i].min(dist[bi].saturating_add(3));
                        }
                    }
                    // +z (dir 1), and its -x (dir 0) diagonal.
                    if let Some((ax, az, ai)) = self.neighbour(x, z, i, 1) {
                        dist[i] = dist[i].min(dist[ai].saturating_add(2));
                        if let Some((_, _, bi)) = self.neighbour(ax, az, ai, 0) {
                            dist[i] = dist[i].min(dist[bi].saturating_add(3));
                        }
                    }
                }
            }
        }
        dist
    }

    /// Removes every span within `radius` cells of a wall or an unwalkable span, so an agent
    /// centred anywhere on what is left keeps its radius off every wall.
    pub fn erode(&mut self, radius: i32) {
        if radius <= 0 {
            return;
        }
        let dist = self.chamfer(|i| {
            if self.areas[i] == AREA_NULL {
                return true;
            }
            let (x, z) = self.coords(i);
            (0..4).any(|d| match self.neighbour(x, z, i, d) {
                Some((_, _, ni)) => self.areas[ni] == AREA_NULL,
                None => true,
            })
        });
        let threshold = (radius * 2) as u16;
        for (i, &d) in dist.iter().enumerate() {
            if d < threshold {
                self.areas[i] = AREA_NULL;
            }
        }
    }

    /// Paints `volume`'s area onto every walkable span whose floor is inside it.
    pub fn mark_volume(&mut self, volume: &AreaVolume) {
        let (min, max) = volume.bounds();
        let x0 = (((min.x - self.bmin.x) / self.cs).floor() as i32).max(0);
        let z0 = (((min.z - self.bmin.z) / self.cs).floor() as i32).max(0);
        let x1 = (((max.x - self.bmin.x) / self.cs).floor() as i32).min(self.width - 1);
        let z1 = (((max.z - self.bmin.z) / self.cs).floor() as i32).min(self.depth - 1);
        for z in z0..=z1 {
            for x in x0..=x1 {
                for i in self.column(x, z) {
                    if self.areas[i] == AREA_NULL {
                        continue;
                    }
                    let p = Vec3::new(
                        self.bmin.x + (x as f32 + 0.5) * self.cs,
                        self.bmin.y + self.spans[i].y as f32 * self.ch,
                        self.bmin.z + (z as f32 + 0.5) * self.cs,
                    );
                    if volume.contains(p) {
                        self.areas[i] = volume.area;
                    }
                }
            }
        }
    }

    /// The distance from every span to the nearest edge of its area (an unwalkable span, a
    /// missing neighbour or a neighbour of another area), blurred once, for the watershed.
    pub fn build_distance_field(&mut self) {
        let dist = self.chamfer(|i| {
            if self.areas[i] == AREA_NULL {
                return true;
            }
            let (x, z) = self.coords(i);
            (0..4).any(|d| match self.neighbour(x, z, i, d) {
                Some((_, _, ni)) => self.areas[ni] != self.areas[i],
                None => true,
            })
        });
        // A 3 x 3 box blur, leaving the thinnest distances alone so narrow passages stay open.
        let mut blurred = dist.clone();
        for z in 0..self.depth {
            for x in 0..self.width {
                for i in self.column(x, z) {
                    let cd = dist[i] as u32;
                    if cd <= 2 {
                        continue;
                    }
                    let mut total = cd;
                    for d in 0..4 {
                        match self.neighbour(x, z, i, d) {
                            Some((ax, az, ai)) => {
                                total += dist[ai] as u32;
                                let d2 = (d + 1) & 3;
                                match self.neighbour(ax, az, ai, d2) {
                                    Some((_, _, bi)) => total += dist[bi] as u32,
                                    None => total += cd,
                                }
                            }
                            None => total += cd * 2,
                        }
                    }
                    blurred[i] = ((total + 5) / 9) as u16;
                }
            }
        }
        self.max_dist = blurred.iter().copied().max().unwrap_or(0);
        self.dist = blurred;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AREA_WALKABLE;

    /// A flat floor of `n` x `n` columns at height 1 with a wall of `wall` columns.
    fn floor(n: i32, wall: impl Fn(i32, i32) -> bool) -> Heightfield {
        let mut hf = Heightfield::new(
            n,
            n,
            Vec3::ZERO,
            Vec3::new(n as f32, 20.0, n as f32),
            1.0,
            0.5,
        );
        for z in 0..n {
            for x in 0..n {
                hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
                if wall(x, z) {
                    hf.add_span(x, z, 2, 20, AREA_NULL, 1);
                }
            }
        }
        hf
    }

    #[test]
    fn neighbours_connect_across_a_step_and_not_up_a_wall() {
        let mut hf = floor(4, |_, _| false);
        hf.add_span(2, 0, 2, 3, AREA_WALKABLE, 1); // a one-cell step in column (2, 0)
        hf.add_span(3, 0, 2, 12, AREA_WALKABLE, 1); // a tall block in (3, 0)
        let chf = CompactHeightfield::build(&hf, 4, 2, 0);
        let i10 = chf.column(1, 0).start;
        assert!(chf.neighbour(1, 0, i10, 2).is_some(), "onto the step");
        let i20 = chf.column(2, 0).start;
        assert!(chf.neighbour(2, 0, i20, 2).is_none(), "up the block");
    }

    #[test]
    fn erosion_keeps_the_radius_off_the_walls() {
        let hf = floor(12, |x, _| x == 6);
        let mut chf = CompactHeightfield::build(&hf, 4, 1, 0);
        chf.erode(2);
        let walkable = |x: i32, z: i32| {
            chf.column(x, z)
                .any(|i| chf.areas[i] != AREA_NULL && chf.spans[i].y == 2)
        };
        // Column 6 is the wall's top (y 40), not floor at 2; 4 and 5 are within two cells.
        assert!(!walkable(5, 6) && !walkable(4, 6));
        assert!(walkable(3, 6));
        assert!(!walkable(7, 6) && !walkable(8, 6) && walkable(9, 6));
        // The map edge counts as a wall too.
        assert!(!walkable(0, 6) && !walkable(1, 6) && walkable(2, 6));
    }

    #[test]
    fn a_volume_paints_only_the_floor_inside_it() {
        let hf = floor(8, |_, _| false);
        let mut chf = CompactHeightfield::build(&hf, 4, 1, 0);
        chf.mark_volume(&AreaVolume {
            center: Vec3::new(2.0, 1.0, 2.0),
            rotation: glam::Quat::IDENTITY,
            half_extents: Vec3::new(1.0, 1.0, 1.0),
            area: 7,
        });
        let area = |x: i32, z: i32| chf.areas[chf.column(x, z).start];
        assert_eq!(area(1, 1), 7);
        assert_eq!(area(2, 2), 7);
        assert_eq!(area(4, 4), AREA_WALKABLE);
    }

    #[test]
    fn the_distance_field_peaks_in_the_middle() {
        let hf = floor(9, |_, _| false);
        let mut chf = CompactHeightfield::build(&hf, 4, 1, 0);
        chf.build_distance_field();
        let d = |x: i32, z: i32| chf.dist[chf.column(x, z).start];
        assert_eq!(d(0, 4), 0);
        assert!(d(4, 4) > d(2, 4) && d(2, 4) > d(1, 4));
        assert_eq!(chf.max_dist, d(4, 4));
    }
}
