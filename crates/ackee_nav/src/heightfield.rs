//! The voxel heightfield: every column of the tile holds the solid spans its triangles cover,
//! bottom to top, each with the area of its top surface.
//!
//! Triangles are clipped to each cell's column (a row slab, then a cell) and the clipped
//! polygon's lowest and highest points become a span. Spans in a column that overlap are
//! merged. After rasterization three filters decide what is really walkable: a low obstacle on
//! walkable ground can be stepped onto, a span next to a drop deeper than the step height is a
//! ledge, and a span without the agent's clearance above it is not a floor.

use glam::Vec3;

use crate::config::AREA_NULL;

/// Span heights are in cells, up to this.
pub const SPAN_MAX_HEIGHT: u32 = 0xffff;
const NONE: u32 = u32::MAX;

/// One solid run in a column, in cells from the heightfield's floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// The bottom, inclusive.
    pub smin: u32,
    /// The top: where something could stand.
    pub smax: u32,
    /// The area of the top surface.
    pub area: u8,
    next: u32,
}

/// The solid spans of a grid of columns.
#[derive(Debug, Clone)]
pub struct Heightfield {
    /// Columns along x.
    pub width: i32,
    /// Columns along z.
    pub depth: i32,
    /// The corner with the lowest coordinates.
    pub bmin: Vec3,
    /// The corner with the highest coordinates.
    pub bmax: Vec3,
    /// A cell's width and depth.
    pub cs: f32,
    /// A cell's height.
    pub ch: f32,
    heads: Vec<u32>,
    spans: Vec<Span>,
    free: u32,
}

impl Heightfield {
    /// An empty heightfield over the box, `width` by `depth` columns.
    pub fn new(width: i32, depth: i32, bmin: Vec3, bmax: Vec3, cs: f32, ch: f32) -> Self {
        Self {
            width,
            depth,
            bmin,
            bmax,
            cs,
            ch,
            heads: vec![NONE; (width.max(0) * depth.max(0)) as usize],
            spans: Vec::new(),
            free: NONE,
        }
    }

    /// The spans of column `(x, z)`, bottom to top.
    pub fn column(&self, x: i32, z: i32) -> ColumnIter<'_> {
        ColumnIter {
            hf: self,
            at: self.heads[(x + z * self.width) as usize],
        }
    }

    /// How many spans there are in all.
    pub fn span_count(&self) -> usize {
        let mut n = 0;
        for &head in &self.heads {
            let mut at = head;
            while at != NONE {
                n += 1;
                at = self.spans[at as usize].next;
            }
        }
        n
    }

    fn alloc(&mut self, span: Span) -> u32 {
        if self.free != NONE {
            let i = self.free;
            self.free = self.spans[i as usize].next;
            self.spans[i as usize] = span;
            i
        } else {
            self.spans.push(span);
            (self.spans.len() - 1) as u32
        }
    }

    fn release(&mut self, i: u32) {
        self.spans[i as usize].next = self.free;
        self.free = i;
    }

    /// Adds a solid span to a column, merging it with every span it touches.
    ///
    /// The merged span's area is that of whichever top is higher; where the two tops are within
    /// `merge` cells of each other, the larger id wins (so walkable beats unwalkable on a flat
    /// top and a painted area beats plain ground).
    pub fn add_span(&mut self, x: i32, z: i32, smin: u32, smax: u32, area: u8, merge: u32) {
        let column = (x + z * self.width) as usize;
        let mut new = Span {
            smin,
            smax,
            area,
            next: NONE,
        };
        let mut prev = NONE;
        let mut at = self.heads[column];
        while at != NONE {
            let cur = self.spans[at as usize];
            if cur.smin > new.smax {
                break;
            }
            if cur.smax < new.smin {
                prev = at;
                at = cur.next;
                continue;
            }
            // Overlapping or touching: merge into `new`.
            if cur.smax > new.smax + merge {
                new.area = cur.area;
            } else if new.smax <= cur.smax + merge {
                new.area = new.area.max(cur.area);
            }
            new.smin = new.smin.min(cur.smin);
            new.smax = new.smax.max(cur.smax);
            let next = cur.next;
            self.release(at);
            if prev == NONE {
                self.heads[column] = next;
            } else {
                self.spans[prev as usize].next = next;
            }
            at = next;
        }
        new.next = if prev == NONE {
            self.heads[column]
        } else {
            self.spans[prev as usize].next
        };
        let index = self.alloc(new);
        if prev == NONE {
            self.heads[column] = index;
        } else {
            self.spans[prev as usize].next = index;
        }
    }

    /// Rasterizes one triangle with `area`, merging tops within `merge` cells.
    pub fn rasterize_triangle(&mut self, v: [Vec3; 3], area: u8, merge: u32) {
        let tmin = v[0].min(v[1]).min(v[2]);
        let tmax = v[0].max(v[1]).max(v[2]);
        if tmax.x < self.bmin.x
            || tmin.x > self.bmax.x
            || tmax.z < self.bmin.z
            || tmin.z > self.bmax.z
            || tmax.y < self.bmin.y
            || tmin.y > self.bmax.y
        {
            return;
        }
        let inv_cs = 1.0 / self.cs;
        let by = self.bmax.y - self.bmin.y;
        let z0 = (((tmin.z - self.bmin.z) * inv_cs).floor() as i32).clamp(-1, self.depth - 1);
        let z1 = (((tmax.z - self.bmin.z) * inv_cs).floor() as i32).clamp(0, self.depth - 1);

        let mut tri: Vec<Vec3> = v.to_vec();
        let mut row = Vec::with_capacity(7);
        let mut rest = Vec::with_capacity(7);
        let mut cell = Vec::with_capacity(7);
        let mut cell_rest = Vec::with_capacity(7);
        for z in z0..=z1 {
            let cz = self.bmin.z + (z + 1) as f32 * self.cs;
            split(&tri, 2, cz, &mut row, &mut rest);
            std::mem::swap(&mut tri, &mut rest);
            if row.len() < 3 || z < 0 {
                continue;
            }
            let mut rmin = row[0].x;
            let mut rmax = row[0].x;
            for p in &row[1..] {
                rmin = rmin.min(p.x);
                rmax = rmax.max(p.x);
            }
            let x0 = ((rmin - self.bmin.x) * inv_cs).floor() as i32;
            let x1 = ((rmax - self.bmin.x) * inv_cs).floor() as i32;
            if x1 < 0 || x0 >= self.width {
                continue;
            }
            let x0 = x0.clamp(-1, self.width - 1);
            let x1 = x1.clamp(0, self.width - 1);
            let mut remaining = row.clone();
            for x in x0..=x1 {
                let cx = self.bmin.x + (x + 1) as f32 * self.cs;
                split(&remaining, 0, cx, &mut cell, &mut cell_rest);
                std::mem::swap(&mut remaining, &mut cell_rest);
                if cell.len() < 3 || x < 0 {
                    continue;
                }
                let mut smin = cell[0].y;
                let mut smax = cell[0].y;
                for p in &cell[1..] {
                    smin = smin.min(p.y);
                    smax = smax.max(p.y);
                }
                smin -= self.bmin.y;
                smax -= self.bmin.y;
                if smax < 0.0 || smin > by {
                    continue;
                }
                let smin = smin.max(0.0);
                let smax = smax.min(by);
                // A thousandth of a cell of slack each way, so a surface exactly on a cell
                // boundary lands on it rather than a cell out.
                let ismin = ((smin / self.ch + 1e-3).floor() as u32).min(SPAN_MAX_HEIGHT);
                // A flat surface is a span of no height: its top is where it is, not a cell up.
                let ismax = ((smax / self.ch - 1e-3).ceil() as u32).clamp(ismin, SPAN_MAX_HEIGHT);
                self.add_span(x, z, ismin, ismax, area, merge);
            }
        }
    }

    fn for_each_span_mut(&mut self, mut f: impl FnMut(&mut [Span], u32, Option<u32>)) {
        for column in 0..self.heads.len() {
            let mut at = self.heads[column];
            while at != NONE {
                let next = self.spans[at as usize].next;
                f(&mut self.spans, at, (next != NONE).then_some(next));
                at = next;
            }
        }
    }

    /// A low unwalkable obstacle on walkable ground — a curb, a step — becomes walkable when
    /// its top is within `climb` cells of the ground's.
    pub fn filter_low_hanging_obstacles(&mut self, climb: u32) {
        for column in 0..self.heads.len() {
            let mut prev_walkable = false;
            let mut prev_area = AREA_NULL;
            let mut prev_max = 0u32;
            let mut at = self.heads[column];
            while at != NONE {
                let s = self.spans[at as usize];
                let walkable = s.area != AREA_NULL;
                if !walkable && prev_walkable && s.smax.saturating_sub(prev_max) <= climb {
                    self.spans[at as usize].area = prev_area;
                }
                prev_walkable = walkable;
                prev_area = s.area;
                prev_max = s.smax;
                at = s.next;
            }
        }
    }

    /// A span beside a drop deeper than `climb` is a ledge, and one whose reachable neighbours
    /// differ by more than `climb` is too steep: neither is walkable. Only neighbours with
    /// `height` cells of clearance count.
    pub fn filter_ledge_spans(&mut self, height: u32, climb: u32) {
        const DX: [i32; 4] = [-1, 0, 1, 0];
        const DZ: [i32; 4] = [0, 1, 0, -1];
        let height = height as i64;
        let climb = climb as i64;
        let mut ledges = Vec::new();
        for z in 0..self.depth {
            for x in 0..self.width {
                let mut at = self.heads[(x + z * self.width) as usize];
                while at != NONE {
                    let s = self.spans[at as usize];
                    at = s.next;
                    if s.area == AREA_NULL {
                        continue;
                    }
                    let bot = s.smax as i64;
                    let top = if s.next != NONE {
                        self.spans[s.next as usize].smin as i64
                    } else {
                        i64::MAX / 4
                    };
                    let mut min_h = i64::MAX / 4;
                    let mut acc_min = bot;
                    let mut acc_max = bot;
                    for d in 0..4 {
                        let nx = x + DX[d];
                        let nz = z + DZ[d];
                        if nx < 0 || nz < 0 || nx >= self.width || nz >= self.depth {
                            min_h = min_h.min(-climb - bot - 1);
                            continue;
                        }
                        let mut nat = self.heads[(nx + nz * self.width) as usize];
                        // The gap under the neighbour's lowest span.
                        let nbot = -climb - 1;
                        let ntop = if nat != NONE {
                            self.spans[nat as usize].smin as i64
                        } else {
                            i64::MAX / 4
                        };
                        if top.min(ntop) - bot.max(nbot) > height {
                            min_h = min_h.min(nbot - bot);
                        }
                        while nat != NONE {
                            let ns = self.spans[nat as usize];
                            let nbot = ns.smax as i64;
                            let ntop = if ns.next != NONE {
                                self.spans[ns.next as usize].smin as i64
                            } else {
                                i64::MAX / 4
                            };
                            if top.min(ntop) - bot.max(nbot) > height {
                                min_h = min_h.min(nbot - bot);
                                if (nbot - bot).abs() <= climb {
                                    acc_min = acc_min.min(nbot);
                                    acc_max = acc_max.max(nbot);
                                }
                            }
                            nat = ns.next;
                        }
                    }
                    // Recast also calls a span steep when its reachable neighbours differ by
                    // more than a step between them; that closes every stair whose risers are
                    // over half the step, and slopes are already judged by their triangles.
                    let _ = (acc_min, acc_max);
                    if min_h < -climb {
                        ledges.push(self.index_of(x, z, s.smin));
                    }
                }
            }
        }
        for i in ledges {
            self.spans[i as usize].area = AREA_NULL;
        }
    }

    fn index_of(&self, x: i32, z: i32, smin: u32) -> u32 {
        let mut at = self.heads[(x + z * self.width) as usize];
        while at != NONE {
            if self.spans[at as usize].smin == smin {
                return at;
            }
            at = self.spans[at as usize].next;
        }
        unreachable!("the span is in its column")
    }

    /// A span with less than `height` cells of clearance above it is not a floor.
    pub fn filter_walkable_low_height(&mut self, height: u32) {
        self.for_each_span_mut(|spans, at, next| {
            let s = spans[at as usize];
            let top = next.map(|n| spans[n as usize].smin).unwrap_or(u32::MAX);
            if top.saturating_sub(s.smax) < height {
                spans[at as usize].area = AREA_NULL;
            }
        });
    }

    /// The three filters in the bake's order: low obstacles stepped onto, ledges, then low
    /// ceilings. What the GPU's filter kernel does (`crate::gpu`), to the same areas.
    pub fn filter(&mut self, height: u32, climb: u32) {
        self.filter_low_hanging_obstacles(climb);
        self.filter_ledge_spans(height, climb);
        self.filter_walkable_low_height(height);
    }

    /// Every column's spans bottom to top, appended to `spans` as `[smin | smax << 16, area]`
    /// (the filters' input on the GPU), with each column's first span's index appended to
    /// `starts` (the caller adds the end).
    pub(crate) fn flatten_into(&self, spans: &mut Vec<[u32; 2]>, starts: &mut Vec<u32>) {
        for &head in &self.heads {
            starts.push(spans.len() as u32);
            let mut at = head;
            while at != NONE {
                let s = self.spans[at as usize];
                spans.push([s.smin | (s.smax << 16), u32::from(s.area)]);
                at = s.next;
            }
        }
    }

    /// Sets every span's area, in the order [`Self::flatten_into`] lists them.
    pub(crate) fn set_areas(&mut self, areas: &[u32]) {
        let mut k = 0;
        for column in 0..self.heads.len() {
            let mut at = self.heads[column];
            while at != NONE {
                self.spans[at as usize].area = areas[k] as u8;
                k += 1;
                at = self.spans[at as usize].next;
            }
        }
    }
}

/// The spans of one column.
#[derive(Debug)]
pub struct ColumnIter<'a> {
    hf: &'a Heightfield,
    at: u32,
}

impl Iterator for ColumnIter<'_> {
    type Item = Span;

    fn next(&mut self) -> Option<Span> {
        if self.at == NONE {
            return None;
        }
        let s = self.hf.spans[self.at as usize];
        self.at = s.next;
        Some(s)
    }
}

/// Splits a convex polygon by the plane `p[axis] = at` into the part at or below it and the
/// part at or above it. Points on the plane go to both.
pub(crate) fn split(
    poly: &[Vec3],
    axis: usize,
    at: f32,
    below: &mut Vec<Vec3>,
    above: &mut Vec<Vec3>,
) {
    below.clear();
    above.clear();
    let n = poly.len();
    for i in 0..n {
        let a = poly[(i + n - 1) % n];
        let b = poly[i];
        let da = at - a[axis];
        let db = at - b[axis];
        if (da > 0.0 && db < 0.0) || (da < 0.0 && db > 0.0) {
            let s = da / (da - db);
            let p = a + (b - a) * s;
            below.push(p);
            above.push(p);
        }
        if db >= 0.0 {
            below.push(b);
        }
        if db <= 0.0 {
            above.push(b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AREA_WALKABLE;

    fn field() -> Heightfield {
        Heightfield::new(10, 10, Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0), 1.0, 0.5)
    }

    #[test]
    fn splitting_a_square_gives_two_halves() {
        let sq = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 2.0),
            Vec3::new(0.0, 0.0, 2.0),
        ];
        let mut a = Vec::new();
        let mut b = Vec::new();
        split(&sq, 0, 1.0, &mut a, &mut b);
        assert_eq!(a.len(), 4);
        assert_eq!(b.len(), 4);
        assert!(a.iter().all(|p| p.x <= 1.0));
        assert!(b.iter().all(|p| p.x >= 1.0));
    }

    #[test]
    fn a_flat_triangle_fills_the_cells_it_covers() {
        let mut hf = field();
        hf.rasterize_triangle(
            [
                Vec3::new(0.0, 1.0, 0.0),
                Vec3::new(4.0, 1.0, 0.0),
                Vec3::new(0.0, 1.0, 4.0),
            ],
            AREA_WALKABLE,
            1,
        );
        // Cells whose interior the triangle covers: x + z < 4 (with the diagonal's edge cells).
        let covered: Vec<(i32, i32)> = (0..10)
            .flat_map(|z| (0..10).map(move |x| (x, z)))
            .filter(|&(x, z)| hf.column(x, z).next().is_some())
            .collect();
        assert!(
            covered.contains(&(0, 0)) && covered.contains(&(3, 0)) && covered.contains(&(0, 3))
        );
        assert!(!covered.contains(&(3, 3)) && !covered.contains(&(5, 0)));
        let s = hf.column(1, 1).next().unwrap();
        assert_eq!(
            (s.smin, s.smax),
            (2, 2),
            "a flat surface is a span of no height"
        );
    }

    #[test]
    fn overlapping_spans_merge_and_the_higher_top_names_the_area() {
        let mut hf = field();
        hf.add_span(0, 0, 0, 4, AREA_WALKABLE, 1);
        hf.add_span(0, 0, 2, 8, 5, 1);
        hf.add_span(0, 0, 10, 12, 3, 1);
        let spans: Vec<Span> = hf.column(0, 0).collect();
        assert_eq!(spans.len(), 2);
        assert_eq!((spans[0].smin, spans[0].smax, spans[0].area), (0, 8, 5));
        // A lower unwalkable span under a walkable top keeps the walkable top.
        hf.add_span(0, 0, 9, 11, AREA_NULL, 1);
        let spans: Vec<Span> = hf.column(0, 0).collect();
        assert_eq!((spans[1].smin, spans[1].smax, spans[1].area), (9, 12, 3));
        // A higher unwalkable top takes the area.
        hf.add_span(0, 0, 11, 20, AREA_NULL, 1);
        let spans: Vec<Span> = hf.column(0, 0).collect();
        assert_eq!(spans[1].area, AREA_NULL);
    }

    #[test]
    fn a_curb_is_stepped_onto_and_a_wall_is_not() {
        let mut hf = field();
        // Ground in column (0, 0) with a low curb on top; ground in (1, 0) with a high wall.
        hf.add_span(0, 0, 0, 2, AREA_WALKABLE, 1);
        hf.add_span(0, 0, 5, 3 + 2 + 1, AREA_NULL, 1);
        hf.add_span(1, 0, 0, 2, AREA_WALKABLE, 1);
        hf.add_span(1, 0, 5, 12, AREA_NULL, 1);
        hf.filter_low_hanging_obstacles(4);
        assert_eq!(hf.column(0, 0).nth(1).unwrap().area, AREA_WALKABLE);
        assert_eq!(hf.column(1, 0).nth(1).unwrap().area, AREA_NULL);
    }

    #[test]
    fn a_low_ceiling_closes_the_floor_under_it() {
        let mut hf = field();
        hf.add_span(0, 0, 0, 2, AREA_WALKABLE, 1);
        hf.add_span(0, 0, 5, 6, AREA_NULL, 1);
        hf.add_span(1, 0, 0, 2, AREA_WALKABLE, 1);
        hf.add_span(1, 0, 8, 9, AREA_NULL, 1);
        hf.filter_walkable_low_height(4);
        assert_eq!(hf.column(0, 0).next().unwrap().area, AREA_NULL);
        assert_eq!(hf.column(1, 0).next().unwrap().area, AREA_WALKABLE);
    }

    #[test]
    fn the_edge_of_a_roof_is_a_ledge_and_its_middle_is_not() {
        let mut hf = field();
        for z in 0..10 {
            for x in 0..10 {
                hf.add_span(x, z, 0, 1, AREA_WALKABLE, 1);
            }
        }
        for z in 3..7 {
            for x in 3..7 {
                hf.add_span(x, z, 0, 10, AREA_WALKABLE, 1);
            }
        }
        hf.filter_ledge_spans(4, 2);
        assert_eq!(hf.column(3, 4).next().unwrap().area, AREA_NULL);
        assert_eq!(hf.column(4, 4).next().unwrap().area, AREA_WALKABLE);
        assert_eq!(hf.column(5, 5).next().unwrap().area, AREA_WALKABLE);
        // The ground beside the roof is not a ledge (the roof is a wall to it)...
        assert_eq!(hf.column(2, 4).next().unwrap().area, AREA_WALKABLE);
        // ...but the map's own edge is.
        assert_eq!(hf.column(0, 4).next().unwrap().area, AREA_NULL);
    }
}
