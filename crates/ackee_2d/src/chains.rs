//! Collider chains: the outline of a layer's solid cells as closed loops, so 2D physics
//! collides with a handful of chains rather than a box a tile (and nothing catches on the
//! seams between boxes).
//!
//! An edge of a solid cell that faces an empty one is part of the outline. The edges are
//! joined head to tail into loops, keeping the solid on the left: an outer boundary runs
//! counter-clockwise and a hole clockwise (y up, in the map's space). Where two solid cells
//! touch only at a corner, the loops turn so the cells stay apart, the same way every time.
//! Straight runs are merged, so a loop's points are its corners.

use std::collections::{BTreeMap, BTreeSet};

/// One closed loop of points in cell units, y up (row `y` spans `-y - 1` to `-y`).
pub type Chain = Vec<[i32; 2]>;

/// The outline of the cells `solid` says are solid among `cells`, as closed chains in a
/// stable order (by their lowest, then leftmost, starting corner).
pub fn chains(
    cells: impl IntoIterator<Item = (i32, i32)>,
    solid: impl Fn(i32, i32) -> bool,
) -> Vec<Chain> {
    // Directed edges in corner coordinates (corner (x, y) is the top-left of cell (x, y)
    // in rows; turned to y up at the end), with the solid on the left walking in grid
    // space where y grows down: each edge runs clockwise around its cell on screen, which
    // is counter-clockwise once y is turned up.
    let mut next: BTreeMap<(i32, i32), Vec<(i32, i32)>> = BTreeMap::new();
    let mut count = 0usize;
    let cells: BTreeSet<(i32, i32)> = cells.into_iter().filter(|&(x, y)| solid(x, y)).collect();
    for &(x, y) in &cells {
        let open = |dx: i32, dy: i32| !cells.contains(&(x + dx, y + dy));
        // In grid space (y down), going around the cell with it on the right of travel
        // on screen means on the left once flipped. Top edge: right to left.
        if open(0, -1) {
            next.entry((x + 1, y)).or_default().push((x, y));
            count += 1;
        }
        // Left edge: top to bottom.
        if open(-1, 0) {
            next.entry((x, y)).or_default().push((x, y + 1));
            count += 1;
        }
        // Bottom edge: left to right.
        if open(0, 1) {
            next.entry((x, y + 1)).or_default().push((x + 1, y + 1));
            count += 1;
        }
        // Right edge: bottom to top.
        if open(1, 0) {
            next.entry((x + 1, y + 1)).or_default().push((x + 1, y));
            count += 1;
        }
    }
    let mut loops = Vec::new();
    let mut used = 0usize;
    while let Some((&start, _)) = next.iter().find(|(_, outs)| !outs.is_empty()) {
        let mut points = vec![start];
        let mut at = start;
        let mut came: Option<(i32, i32)> = None;
        loop {
            let outs = next
                .get_mut(&at)
                .expect("every corner reached has an edge out");
            // At a corner with two ways out (cells touching diagonally), turn back toward the
            // cell the loop came along, which keeps the two cells' loops apart.
            let pick = match (outs.len(), came) {
                (1, _) | (_, None) => 0,
                (_, Some(direction)) => {
                    let mut best = 0;
                    let mut best_turn = i32::MAX;
                    for (i, &to) in outs.iter().enumerate() {
                        let out = (to.0 - at.0, to.1 - at.1);
                        // Cross product in grid space (y down): the most negative turn is
                        // the one around the cell the loop is following.
                        let turn = direction.0 * out.1 - direction.1 * out.0;
                        if turn < best_turn {
                            best_turn = turn;
                            best = i;
                        }
                    }
                    best
                }
            };
            let to = outs.remove(pick);
            used += 1;
            came = Some((to.0 - at.0, to.1 - at.1));
            at = to;
            if at == start {
                break;
            }
            points.push(at);
        }
        loops.push(simplify(points));
    }
    debug_assert_eq!(used, count, "every edge is used once");
    // y up, and a stable order.
    let mut chains: Vec<Chain> = loops
        .into_iter()
        .map(|points| points.into_iter().map(|(x, y)| [x, -y]).collect())
        .collect();
    for chain in &mut chains {
        let first = (0..chain.len())
            .min_by_key(|&i| (chain[i][1], chain[i][0]))
            .unwrap_or(0);
        chain.rotate_left(first);
    }
    chains.sort();
    chains
}

/// Drops the points in the middle of straight runs.
fn simplify(points: Vec<(i32, i32)>) -> Vec<(i32, i32)> {
    let n = points.len();
    (0..n)
        .filter(|&i| {
            let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0) != 0
        })
        .map(|i| points[i])
        .collect()
}

/// A chain's signed area in cells (positive counter-clockwise, y up).
pub fn signed_area(chain: &Chain) -> i64 {
    let n = chain.len();
    (0..n)
        .map(|i| {
            let (a, b) = (chain[i], chain[(i + 1) % n]);
            i64::from(a[0]) * i64::from(b[1]) - i64::from(b[0]) * i64::from(a[1])
        })
        .sum::<i64>()
        / 2
}

/// A chain's length in cell edges.
pub fn perimeter(chain: &Chain) -> i64 {
    let n = chain.len();
    (0..n)
        .map(|i| {
            let (a, b) = (chain[i], chain[(i + 1) % n]);
            i64::from((a[0] - b[0]).abs() + (a[1] - b[1]).abs())
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_rows(rows: &[&str]) -> Vec<(i32, i32)> {
        rows.iter()
            .enumerate()
            .flat_map(|(y, row)| {
                row.chars()
                    .enumerate()
                    .filter(|(_, c)| *c == '#')
                    .map(move |(x, _)| (x as i32, y as i32))
            })
            .collect()
    }

    fn of(rows: &[&str]) -> Vec<Chain> {
        chains(from_rows(rows), |_, _| true)
    }

    #[test]
    fn a_block_is_one_rectangle() {
        let chains = of(&["###", "###"]);
        assert_eq!(chains, vec![vec![[0, -2], [3, -2], [3, 0], [0, 0]]]);
        assert_eq!(signed_area(&chains[0]), 6, "counter-clockwise, y up");
    }

    #[test]
    fn a_hole_runs_the_other_way() {
        let chains = of(&["###", "#.#", "###"]);
        assert_eq!(chains.len(), 2);
        let areas: Vec<i64> = chains.iter().map(signed_area).collect();
        assert!(areas.contains(&9) && areas.contains(&-1), "{areas:?}");
    }

    #[test]
    fn cells_touching_at_a_corner_stay_apart() {
        let chains = of(&["#.", ".#"]);
        assert_eq!(chains.len(), 2);
        assert!(chains.iter().all(|c| signed_area(c) == 1 && c.len() == 4));
    }

    #[test]
    fn no_gaps_and_no_edge_twice_on_a_ragged_map() {
        // A deterministic jumble: every exposed cell edge is in exactly one chain.
        let mut cells = Vec::new();
        let mut seed = 12345u32;
        for y in 0..40 {
            for x in 0..40 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if seed >> 30 != 0 {
                    cells.push((x, y));
                }
            }
        }
        let set: BTreeSet<_> = cells.iter().copied().collect();
        let exposed: i64 = cells
            .iter()
            .map(|&(x, y)| {
                [(0, -1), (1, 0), (0, 1), (-1, 0)]
                    .iter()
                    .filter(|(dx, dy)| !set.contains(&(x + dx, y + dy)))
                    .count() as i64
            })
            .sum();
        let chains = chains(cells.iter().copied(), |_, _| true);
        assert_eq!(
            chains.iter().map(perimeter).sum::<i64>(),
            exposed,
            "no gaps"
        );
        // Each unit edge appears once across all chains.
        let mut edges = BTreeSet::new();
        for chain in &chains {
            for i in 0..chain.len() {
                let (a, b) = (chain[i], chain[(i + 1) % chain.len()]);
                let steps = (a[0] - b[0]).abs() + (a[1] - b[1]).abs();
                let (sx, sy) = ((b[0] - a[0]).signum(), (b[1] - a[1]).signum());
                for k in 0..steps {
                    let p = [a[0] + sx * k, a[1] + sy * k];
                    let q = [p[0] + sx, p[1] + sy];
                    let key = (p.min(q), p.max(q));
                    assert!(edges.insert(key), "edge {key:?} twice");
                }
            }
        }
        // And the areas add up to the cells.
        assert_eq!(
            chains.iter().map(signed_area).sum::<i64>(),
            cells.len() as i64
        );
    }
}
