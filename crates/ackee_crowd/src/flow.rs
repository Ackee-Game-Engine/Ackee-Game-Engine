//! Flow fields: one search out from a goal, and every cell told which way to go.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use glam::Vec2;

use crate::grid::Walkable;

/// A step's cost: ten along an axis, fourteen on a diagonal (√2 × 10, rounded), so the search is
/// in integers and breaks ties the same way everywhere.
const STRAIGHT: u32 = 10;
const DIAGONAL: u32 = 14;

/// The eight neighbours, in the order ties are broken.
const STEPS: [(i64, i64, u32); 8] = [
    (1, 0, STRAIGHT),
    (-1, 0, STRAIGHT),
    (0, 1, STRAIGHT),
    (0, -1, STRAIGHT),
    (1, 1, DIAGONAL),
    (-1, 1, DIAGONAL),
    (1, -1, DIAGONAL),
    (-1, -1, DIAGONAL),
];

/// For each cell of a walkable grid, the way towards one goal.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowField {
    /// The cost of reaching the goal from each cell; `u32::MAX` where it cannot be reached.
    pub cost: Vec<u32>,
    /// Each cell's direction, a unit vector; zero in the goal's cell and where it cannot be
    /// reached.
    pub direction: Vec<Vec2>,
    pub goal: Vec2,
}

impl FlowField {
    /// The field towards `goal`: Dijkstra out from its cell, then each cell pointed at its
    /// cheapest neighbour. A diagonal step needs both cells beside it open, so no one cuts a
    /// corner.
    pub fn towards(walkable: &Walkable, goal: Vec2) -> Self {
        let count = walkable.width * walkable.height;
        let mut cost = vec![u32::MAX; count];
        let mut direction = vec![Vec2::ZERO; count];
        let Some((gx, gy)) = walkable.coords(goal) else {
            return Self {
                cost,
                direction,
                goal,
            };
        };
        let width = walkable.width;
        let start = gy * width + gx;
        cost[start] = 0;
        let mut open = BinaryHeap::new();
        open.push(Reverse((0u32, start)));
        while let Some(Reverse((at_cost, at))) = open.pop() {
            if at_cost > cost[at] {
                continue;
            }
            let (x, y) = ((at % width) as i64, (at / width) as i64);
            for (dx, dy, step) in STEPS {
                let (nx, ny) = (x + dx, y + dy);
                if walkable.is_blocked(nx, ny) || !can_step(walkable, x, y, dx, dy) {
                    continue;
                }
                let next = ny as usize * width + nx as usize;
                let next_cost = at_cost + step;
                if next_cost < cost[next] {
                    cost[next] = next_cost;
                    open.push(Reverse((next_cost, next)));
                }
            }
        }
        for at in 0..count {
            if cost[at] == u32::MAX || at == start {
                continue;
            }
            let (x, y) = ((at % width) as i64, (at / width) as i64);
            let mut best: Option<(u32, i64, i64)> = None;
            for (dx, dy, _) in STEPS {
                let (nx, ny) = (x + dx, y + dy);
                if walkable.is_blocked(nx, ny) || !can_step(walkable, x, y, dx, dy) {
                    continue;
                }
                let c = cost[ny as usize * width + nx as usize];
                if best.is_none_or(|(b, _, _)| c < b) {
                    best = Some((c, dx, dy));
                }
            }
            if let Some((_, dx, dy)) = best {
                direction[at] = Vec2::new(dx as f32, dy as f32).normalize();
            }
        }
        Self {
            cost,
            direction,
            goal,
        }
    }

    /// The way to go from `point`, or `None` where the field has none (the goal's own cell, a
    /// blocked or unreachable cell, off the grid).
    pub fn direction_at(&self, walkable: &Walkable, point: Vec2) -> Option<Vec2> {
        let cell = walkable.cell_of(point)?;
        let direction = self.direction[cell];
        (direction != Vec2::ZERO).then_some(direction)
    }

    /// Whether `point` can reach the goal at all.
    pub fn reaches(&self, walkable: &Walkable, point: Vec2) -> bool {
        walkable
            .cell_of(point)
            .is_some_and(|cell| self.cost[cell] != u32::MAX)
    }
}

/// A diagonal step is allowed only past two open cells.
fn can_step(walkable: &Walkable, x: i64, y: i64, dx: i64, dy: i64) -> bool {
    dx == 0 || dy == 0 || (!walkable.is_blocked(x + dx, y) && !walkable.is_blocked(x, y + dy))
}
