//! The ground agents walk on, and who is near whom.

use std::collections::BTreeMap;

use glam::Vec2;

use crate::Agent;

/// A grid over the ground: each cell walkable or not. Outside the grid is not walkable.
#[derive(Debug, Clone, PartialEq)]
pub struct Walkable {
    /// The corner of cell (0, 0), on the ground plane.
    pub origin: Vec2,
    /// A cell's side, metres.
    pub cell: f32,
    pub width: usize,
    pub height: usize,
    /// Row by row from the origin; true where an agent cannot stand.
    pub blocked: Vec<bool>,
}

impl Walkable {
    /// An open grid of `width` by `height` cells.
    pub fn open(origin: Vec2, cell: f32, width: usize, height: usize) -> Self {
        Self {
            origin,
            cell: cell.max(1e-3),
            width,
            height,
            blocked: vec![false; width * height],
        }
    }

    /// A grid whose cells are walkable where `walkable(centre)` says so: the navigation mesh
    /// sampled, usually.
    pub fn sample(
        origin: Vec2,
        cell: f32,
        width: usize,
        height: usize,
        walkable: impl Fn(Vec2) -> bool,
    ) -> Self {
        let mut grid = Self::open(origin, cell, width, height);
        for y in 0..height {
            for x in 0..width {
                let centre = grid.centre(x, y);
                grid.blocked[y * width + x] = !walkable(centre);
            }
        }
        grid
    }

    /// Blocks every cell whose centre is inside the rectangle from `min` to `max`.
    pub fn block(&mut self, min: Vec2, max: Vec2) {
        for y in 0..self.height {
            for x in 0..self.width {
                let c = self.centre(x, y);
                if c.x >= min.x && c.x <= max.x && c.y >= min.y && c.y <= max.y {
                    self.blocked[y * self.width + x] = true;
                }
            }
        }
    }

    pub fn centre(&self, x: usize, y: usize) -> Vec2 {
        self.origin + Vec2::new(x as f32 + 0.5, y as f32 + 0.5) * self.cell
    }

    /// The cell a point is in, as (x, y), if it is on the grid.
    pub fn coords(&self, point: Vec2) -> Option<(usize, usize)> {
        let local = (point - self.origin) / self.cell;
        if local.x < 0.0 || local.y < 0.0 {
            return None;
        }
        let (x, y) = (local.x.floor() as usize, local.y.floor() as usize);
        (x < self.width && y < self.height).then_some((x, y))
    }

    /// The index of the cell a point is in.
    pub fn cell_of(&self, point: Vec2) -> Option<usize> {
        self.coords(point).map(|(x, y)| y * self.width + x)
    }

    pub fn is_blocked(&self, x: i64, y: i64) -> bool {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return true;
        }
        self.blocked[y as usize * self.width + x as usize]
    }

    /// Whether a circle at `point` touches a blocked cell (or leaves the grid).
    pub fn hits(&self, point: Vec2, radius: f32) -> bool {
        let local = (point - self.origin) / self.cell;
        let reach = radius / self.cell;
        let (x0, x1) = (
            (local.x - reach).floor() as i64,
            (local.x + reach).floor() as i64,
        );
        let (y0, y1) = (
            (local.y - reach).floor() as i64,
            (local.y + reach).floor() as i64,
        );
        for y in y0..=y1 {
            for x in x0..=x1 {
                if !self.is_blocked(x, y) {
                    continue;
                }
                // The nearest point of the cell to the circle's centre.
                let nearest = Vec2::new(
                    local.x.clamp(x as f32, x as f32 + 1.0),
                    local.y.clamp(y as f32, y as f32 + 1.0),
                );
                if (nearest - local).length_squared() < reach * reach {
                    return true;
                }
            }
        }
        false
    }

    /// Moves a circle by `delta`, sliding along what it would walk into: the whole move if it
    /// is clear, else along x alone, else along y alone, else not at all. A circle already
    /// stuck (pushed into a wall) may move as it likes, so it can get out.
    pub fn slide(&self, from: Vec2, delta: Vec2, radius: f32) -> Vec2 {
        if self.hits(from, radius) {
            return from + delta;
        }
        let whole = from + delta;
        if !self.hits(whole, radius) {
            return whole;
        }
        let along_x = from + Vec2::new(delta.x, 0.0);
        if !self.hits(along_x, radius) {
            return along_x;
        }
        let along_y = from + Vec2::new(0.0, delta.y);
        if !self.hits(along_y, radius) {
            return along_y;
        }
        from
    }
}

/// Agents by square cell of the reach, each cell's slots in order.
pub(crate) struct Neighbours {
    reach: f32,
    cells: BTreeMap<(i64, i64), Vec<usize>>,
}

impl Neighbours {
    pub(crate) fn build(agents: &[Option<Agent>], reach: f32) -> Self {
        let reach = reach.max(1e-3);
        let mut cells: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
        for (slot, agent) in agents.iter().enumerate() {
            if let Some(agent) = agent {
                cells
                    .entry(Self::key(reach, agent.position))
                    .or_default()
                    .push(slot);
            }
        }
        Self { reach, cells }
    }

    fn key(reach: f32, point: Vec2) -> (i64, i64) {
        (
            (point.x / reach).floor() as i64,
            (point.y / reach).floor() as i64,
        )
    }

    /// Every other agent in the nine cells around `slot`'s, in slot order.
    pub(crate) fn within(&self, agents: &[Option<Agent>], slot: usize) -> Vec<usize> {
        let Some(agent) = agents[slot].as_ref() else {
            return Vec::new();
        };
        let (cx, cy) = Self::key(self.reach, agent.position);
        let mut out = Vec::new();
        for y in cy - 1..=cy + 1 {
            for x in cx - 1..=cx + 1 {
                if let Some(slots) = self.cells.get(&(x, y)) {
                    out.extend(slots.iter().copied().filter(|&s| s != slot));
                }
            }
        }
        out.sort_unstable();
        out
    }

    /// The nearest `max` other agents within the reach of `slot`, nearest first, ties by slot.
    pub(crate) fn near(&self, agents: &[Option<Agent>], slot: usize, max: usize) -> Vec<Agent> {
        let Some(agent) = agents[slot].as_ref() else {
            return Vec::new();
        };
        let mut found: Vec<(f32, usize)> = self
            .within(agents, slot)
            .into_iter()
            .filter_map(|other| {
                let distance = agents[other]?.position.distance_squared(agent.position);
                (distance <= self.reach * self.reach).then_some((distance, other))
            })
            .collect();
        found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        found.truncate(max);
        found
            .into_iter()
            .filter_map(|(_, other)| agents[other])
            .collect()
    }
}
