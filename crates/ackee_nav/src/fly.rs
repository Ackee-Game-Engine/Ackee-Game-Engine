//! Flyers: a coarse 3D occupancy grid and A* through its free cells.
//!
//! The grid is the scene rasterized at the flyer's cell size, reusing the walking bake's voxel
//! heightfield: a cell is solid when a solid span passes through it, and everything below the
//! lowest surface of a column is solid too, so nothing flies through the ground. The cell is at
//! least twice the agent's radius, so an agent at the centre of a free cell clears every solid
//! one without growing the obstacles. Paths go through the 26 neighbours of a cell without
//! cutting a corner, then keep only the points they cannot see past.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use glam::{IVec3, Vec3};

use crate::config::{AREA_WALKABLE, AgentType, BakeSettings, NavInput};
use crate::heightfield::Heightfield;
use crate::query::{POINT_END, POINT_START, Path, PathPoint, Rng};

/// A flyer's occupancy grid.
#[derive(Debug, Clone, PartialEq)]
pub struct FlyGrid {
    /// The corner with the lowest coordinates.
    pub origin: Vec3,
    /// A cell's size.
    pub cell: f32,
    /// Cells along x, y and z.
    pub dims: IVec3,
    /// One bit per cell, x fastest, then z, then y.
    pub solid: Vec<u64>,
    /// The navigation version it was last built at.
    pub version: u64,
}

impl FlyGrid {
    /// Moves the grid by `-delta` with the rest of the world (Phase 55c).
    pub fn shift_origin(&mut self, delta: Vec3) {
        self.origin -= delta;
    }

    /// Builds the grid for `agent` from every triangle of `input` within the bounds.
    pub fn build(input: &NavInput, settings: &BakeSettings, agent: &AgentType) -> Self {
        let cell = settings.fly_cell_size.max(agent.radius * 2.0).max(0.05);
        let ext = settings.bounds_max - settings.bounds_min;
        let dims = IVec3::new(
            ((ext.x / cell).ceil() as i32).max(1),
            ((ext.y / cell).ceil() as i32).max(1),
            ((ext.z / cell).ceil() as i32).max(1),
        );
        let count = (dims.x * dims.y * dims.z) as usize;
        let mut grid = Self {
            origin: settings.bounds_min,
            cell,
            dims,
            solid: vec![0; count.div_ceil(64)],
            version: 0,
        };
        let hf = grid.heightfield(input, None);
        for z in 0..dims.z {
            for x in 0..dims.x {
                grid.fill_column(&hf, x, z);
            }
        }
        grid
    }

    /// Builds the columns over `min`..`max` (seen from above) again from `input` and leaves
    /// the rest as they were: what a rebake round a gate needs, for a fraction of a whole
    /// build. The columns come out as a whole build makes them, because the heightfield is
    /// the whole grid's and every triangle that reaches a column is rasterized into it.
    pub fn rebuild_region(&mut self, input: &NavInput, min: Vec3, max: Vec3) {
        let lo = self.cell_of(min);
        let hi = self.cell_of(max);
        let (x0, x1) = (lo.x.max(0), hi.x.min(self.dims.x - 1));
        let (z0, z1) = (lo.z.max(0), hi.z.min(self.dims.z - 1));
        if x0 > x1 || z0 > z1 {
            return;
        }
        // The region's columns, a cell wider, from above: the triangles that can reach them.
        let reach = (
            self.origin + Vec3::new((x0 - 1) as f32, 0.0, (z0 - 1) as f32) * self.cell,
            self.origin + Vec3::new((x1 + 2) as f32, 0.0, (z1 + 2) as f32) * self.cell,
        );
        let hf = self.heightfield(input, Some(reach));
        for z in z0..=z1 {
            for x in x0..=x1 {
                for y in 0..self.dims.y {
                    let i = self.index(IVec3::new(x, y, z));
                    self.solid[i / 64] &= !(1 << (i % 64));
                }
                self.fill_column(&hf, x, z);
            }
        }
    }

    /// The scene rasterized over the whole grid at its cell size: every triangle, or those
    /// whose box from above meets `only`.
    fn heightfield(&self, input: &NavInput, only: Option<(Vec3, Vec3)>) -> Heightfield {
        let bmax = self.origin + self.dims.as_vec3() * self.cell;
        let mut hf = Heightfield::new(
            self.dims.x,
            self.dims.z,
            self.origin,
            bmax,
            self.cell,
            self.cell * 0.5,
        );
        for tri in &input.triangles {
            let v = [
                input.vertices[tri[0] as usize],
                input.vertices[tri[1] as usize],
                input.vertices[tri[2] as usize],
            ];
            if let Some((rmin, rmax)) = only {
                let tmin = v[0].min(v[1]).min(v[2]);
                let tmax = v[0].max(v[1]).max(v[2]);
                if tmax.x < rmin.x || tmin.x > rmax.x || tmax.z < rmin.z || tmin.z > rmax.z {
                    continue;
                }
            }
            hf.rasterize_triangle(v, AREA_WALKABLE, 0);
        }
        hf
    }

    /// One column's cells from the heightfield: solid through every span, and everything
    /// under the lowest.
    fn fill_column(&mut self, hf: &Heightfield, x: i32, z: i32) {
        let ch = self.cell * 0.5;
        let mut first = true;
        for s in hf.column(x, z) {
            let lo = if first {
                0
            } else {
                (s.smin as f32 * ch / self.cell).floor() as i32
            };
            first = false;
            let hi = ((s.smax as f32 * ch / self.cell).ceil() as i32).min(self.dims.y);
            for y in lo.max(0)..hi.max(lo.max(0) + 1).min(self.dims.y) {
                self.set_solid(IVec3::new(x, y, z));
            }
        }
    }

    fn index(&self, c: IVec3) -> usize {
        (c.x + c.z * self.dims.x + c.y * self.dims.x * self.dims.z) as usize
    }

    fn set_solid(&mut self, c: IVec3) {
        let i = self.index(c);
        self.solid[i / 64] |= 1 << (i % 64);
    }

    /// Whether a cell is inside the grid.
    pub fn contains(&self, c: IVec3) -> bool {
        c.x >= 0
            && c.y >= 0
            && c.z >= 0
            && c.x < self.dims.x
            && c.y < self.dims.y
            && c.z < self.dims.z
    }

    /// Whether a cell is solid (outside the grid counts as solid).
    pub fn is_solid(&self, c: IVec3) -> bool {
        if !self.contains(c) {
            return true;
        }
        let i = self.index(c);
        self.solid[i / 64] & (1 << (i % 64)) != 0
    }

    /// The cell a point is in.
    pub fn cell_of(&self, p: Vec3) -> IVec3 {
        ((p - self.origin) / self.cell).floor().as_ivec3()
    }

    /// A cell's centre.
    pub fn centre(&self, c: IVec3) -> Vec3 {
        self.origin + (c.as_vec3() + Vec3::splat(0.5)) * self.cell
    }

    /// The free cell nearest `p` within `reach` cells, in a fixed search order.
    pub fn nearest_free(&self, p: Vec3, reach: i32) -> Option<IVec3> {
        let c = self.cell_of(p);
        if self.contains(c) && !self.is_solid(c) {
            return Some(c);
        }
        let mut best: Option<(f32, IVec3)> = None;
        for r in 1..=reach {
            for dy in -r..=r {
                for dz in -r..=r {
                    for dx in -r..=r {
                        if dx.abs() != r && dy.abs() != r && dz.abs() != r {
                            continue;
                        }
                        let n = c + IVec3::new(dx, dy, dz);
                        if self.is_solid(n) {
                            continue;
                        }
                        let d = (self.centre(n) - p).length_squared();
                        if best.is_none_or(|(bd, _)| d < bd) {
                            best = Some((d, n));
                        }
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        best.map(|(_, c)| c)
    }

    /// Whether the straight line from `a` to `b` stays in free cells.
    pub fn clear_line(&self, a: Vec3, b: Vec3) -> bool {
        let len = (b - a).length();
        let steps = ((len / (self.cell * 0.25)).ceil() as i32).max(1);
        (0..=steps).all(|k| {
            let p = a + (b - a) * (k as f32 / steps as f32);
            !self.is_solid(self.cell_of(p))
        })
    }

    fn can_move(&self, from: IVec3, d: IVec3) -> bool {
        // Every cell of the box spanned by the move must be free: no corner is cut.
        for y in 0..=d.y.abs() {
            for z in 0..=d.z.abs() {
                for x in 0..=d.x.abs() {
                    let c = from + IVec3::new(x * d.x.signum(), y * d.y.signum(), z * d.z.signum());
                    if self.is_solid(c) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// A path from `start` to `end`; partial (to the cell nearest the goal) when it cannot be
    /// reached within `max_nodes` cells.
    pub fn find_path(&self, start: Vec3, end: Vec3, max_nodes: usize) -> Option<Path> {
        let s = self.nearest_free(start, 3)?;
        let (e, end_free) = match self.nearest_free(end, 3) {
            Some(e) => (e, true),
            None => (self.cell_of(end), false),
        };
        let mut g: HashMap<IVec3, (f32, IVec3)> = HashMap::new();
        let mut open: BinaryHeap<Reverse<(u32, u32, IVec3Key)>> = BinaryHeap::new();
        let h = |c: IVec3| (self.centre(c) - self.centre(e)).length() * 0.999;
        g.insert(s, (0.0, s));
        let mut order = 0u32;
        open.push(Reverse((h(s).to_bits(), order, IVec3Key(s))));
        let mut closed: HashMap<IVec3, ()> = HashMap::new();
        let mut best = (h(s), s);
        let mut reached = false;
        while let Some(Reverse((_, _, IVec3Key(c)))) = open.pop() {
            if closed.contains_key(&c) {
                continue;
            }
            closed.insert(c, ());
            if c == e {
                reached = true;
                break;
            }
            if closed.len() >= max_nodes {
                break;
            }
            let gc = g[&c].0;
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for dx in -1..=1 {
                        let d = IVec3::new(dx, dy, dz);
                        if d == IVec3::ZERO {
                            continue;
                        }
                        let n = c + d;
                        if closed.contains_key(&n) || !self.can_move(c, d) {
                            continue;
                        }
                        let ng = gc + d.as_vec3().length() * self.cell;
                        if g.get(&n).is_some_and(|&(og, _)| og <= ng) {
                            continue;
                        }
                        g.insert(n, (ng, c));
                        let hn = h(n);
                        if hn < best.0 {
                            best = (hn, n);
                        }
                        order += 1;
                        open.push(Reverse(((ng + hn).to_bits(), order, IVec3Key(n))));
                    }
                }
            }
        }
        let last = if reached { e } else { best.1 };
        let mut cells = vec![last];
        let mut at = last;
        while at != s {
            at = g[&at].1;
            cells.push(at);
        }
        cells.reverse();
        let goal = if reached && end_free && !self.is_solid(self.cell_of(end)) {
            end
        } else {
            self.centre(last)
        };
        let from = if self.is_solid(self.cell_of(start)) {
            self.centre(s)
        } else {
            start
        };
        let mut raw: Vec<Vec3> = cells.iter().map(|&c| self.centre(c)).collect();
        raw[0] = from;
        let n = raw.len();
        raw[n - 1] = goal;
        // Keep only the corners the line of sight needs.
        let mut kept = vec![raw[0]];
        let mut i = 0;
        while i + 1 < raw.len() {
            let mut j = raw.len() - 1;
            while j > i + 1 && !self.clear_line(raw[i], raw[j]) {
                j -= 1;
            }
            kept.push(raw[j]);
            i = j;
        }
        let count = kept.len();
        let points = kept
            .into_iter()
            .enumerate()
            .map(|(k, pos)| PathPoint {
                pos,
                flags: if k == 0 { POINT_START } else { 0 }
                    | if k + 1 == count { POINT_END } else { 0 },
                link: None,
            })
            .collect();
        Some(Path {
            points,
            partial: !reached || !end_free,
            corridor: Vec::new(),
        })
    }

    /// The top of the solid under `p`, if there is any within the grid.
    pub fn floor_height(&self, p: Vec3) -> Option<f32> {
        let c = self.cell_of(p);
        let mut y = c.y.min(self.dims.y - 1);
        while y >= 0 {
            if self.is_solid(IVec3::new(c.x, y, c.z)) {
                return Some(self.origin.y + (y + 1) as f32 * self.cell);
            }
            y -= 1;
        }
        None
    }

    /// A random free point within `radius` of `center`, from the seed.
    pub fn random_point(&self, center: Vec3, radius: f32, seed: u64) -> Option<Vec3> {
        let mut rng = Rng(seed);
        let c = self.cell_of(center);
        let r = (radius / self.cell).ceil() as i32;
        let mut chosen = None;
        let mut count = 0u32;
        for dy in -r..=r {
            for dz in -r..=r {
                for dx in -r..=r {
                    let n = c + IVec3::new(dx, dy, dz);
                    if self.is_solid(n) || (self.centre(n) - center).length() > radius {
                        continue;
                    }
                    count += 1;
                    if rng.next_u64().is_multiple_of(count as u64) {
                        chosen = Some(n);
                    }
                }
            }
        }
        chosen.map(|n| self.centre(n))
    }
}

/// Orders cells for the open list's tie-break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IVec3Key(IVec3);

impl PartialOrd for IVec3Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for IVec3Key {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.0.y, self.0.z, self.0.x).cmp(&(other.0.y, other.0.z, other.0.x))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world() -> (NavInput, BakeSettings) {
        let mut input = NavInput::default();
        input.add_box(Vec3::new(-10.0, -1.0, -10.0), Vec3::new(10.0, 0.0, 10.0));
        // A wall across x = 0, 6 m high, the full depth.
        input.add_box(Vec3::new(-0.5, 0.0, -10.0), Vec3::new(0.5, 6.0, 10.0));
        let settings = BakeSettings {
            bounds_min: Vec3::new(-10.0, -1.0, -10.0),
            bounds_max: Vec3::new(10.0, 12.0, 10.0),
            fly_cell_size: 1.0,
            ..BakeSettings::default()
        };
        (input, settings)
    }

    fn flyer() -> AgentType {
        AgentType {
            fly: true,
            radius: 0.3,
            ..AgentType::human("wisp")
        }
    }

    #[test]
    fn a_flyer_goes_over_a_wall_and_never_underground() {
        let (input, settings) = world();
        let grid = FlyGrid::build(&input, &settings, &flyer());
        assert!(grid.is_solid(grid.cell_of(Vec3::new(5.0, -0.5, 5.0))));
        let path = grid
            .find_path(Vec3::new(-5.0, 1.5, 0.0), Vec3::new(5.0, 1.5, 0.0), 10_000)
            .unwrap();
        assert!(!path.partial);
        assert!(
            path.points.iter().any(|p| p.pos.y > 6.0),
            "{:?}",
            path.points
        );
        for w in path.points.windows(2) {
            assert!(grid.clear_line(w[0].pos, w[1].pos));
        }
    }

    #[test]
    fn a_flyer_takes_an_arch_it_fits() {
        let (_, settings) = world();
        // A wall with a 2 m-wide, 3 m-high arch at z = 0..2 (x = 0).
        let mut input = NavInput::default();
        input.add_box(Vec3::new(-10.0, -1.0, -10.0), Vec3::new(10.0, 0.0, 10.0));
        input.add_box(Vec3::new(-0.5, 0.0, -10.0), Vec3::new(0.5, 11.0, 0.0));
        input.add_box(Vec3::new(-0.5, 0.0, 2.0), Vec3::new(0.5, 11.0, 10.0));
        input.add_box(Vec3::new(-0.5, 3.0, 0.0), Vec3::new(0.5, 11.0, 2.0));
        let grid = FlyGrid::build(&input, &settings, &flyer());
        let path = grid
            .find_path(Vec3::new(-5.0, 1.5, 1.0), Vec3::new(5.0, 1.5, 1.0), 10_000)
            .unwrap();
        assert!(!path.partial);
        assert!(path.points.iter().all(|p| p.pos.y < 3.0));
    }

    #[test]
    fn a_region_rebuilt_matches_a_whole_build() {
        let (mut input, settings) = world();
        let before = FlyGrid::build(&input, &settings, &flyer());
        // A pillar goes up by the wall; the region round it is rebuilt.
        input.add_box(Vec3::new(3.0, 0.0, 3.0), Vec3::new(4.0, 8.0, 4.0));
        let whole = FlyGrid::build(&input, &settings, &flyer());
        assert_ne!(before, whole);
        let mut rebuilt = before.clone();
        rebuilt.rebuild_region(&input, Vec3::new(2.5, 0.0, 2.5), Vec3::new(4.5, 0.0, 4.5));
        assert_eq!(rebuilt, whole);
    }

    #[test]
    fn the_same_query_gives_the_same_points() {
        let (input, settings) = world();
        let grid = FlyGrid::build(&input, &settings, &flyer());
        let a = grid.find_path(Vec3::new(-5.0, 1.5, -3.0), Vec3::new(6.0, 2.5, 4.0), 10_000);
        let b = grid.find_path(Vec3::new(-5.0, 1.5, -3.0), Vec3::new(6.0, 2.5, 4.0), 10_000);
        assert_eq!(a, b);
        let r = grid
            .random_point(Vec3::new(3.0, 2.0, 3.0), 3.0, 42)
            .unwrap();
        assert_eq!(
            Some(r),
            grid.random_point(Vec3::new(3.0, 2.0, 3.0), 3.0, 42)
        );
        assert!(!grid.is_solid(grid.cell_of(r)));
    }
}
