//! Blend spaces: clips placed along a line or on a plane, and the weights a point between
//! them gives each.
//!
//! The weights are the whole of it; the evaluator does the blending, and keeps the clips in
//! step by advancing them on a shared phase (see `graph.rs`), so a walk and a run put the
//! same foot down at the same moment whatever the mix.

/// The weight of each sample for `x` on a line. Between two samples the nearer gets more;
/// beyond the ends the end sample gets everything. Samples may be in any order.
pub fn weights_1d(positions: &[f32], x: f32) -> Vec<f32> {
    let mut weights = vec![0.0; positions.len()];
    if positions.is_empty() {
        return weights;
    }
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by(|&a, &b| positions[a].total_cmp(&positions[b]).then(a.cmp(&b)));
    let (first, last) = (order[0], order[order.len() - 1]);
    if x.is_nan() || x <= positions[first] {
        weights[first] = 1.0;
        return weights;
    }
    if x >= positions[last] {
        weights[last] = 1.0;
        return weights;
    }
    for pair in order.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if x <= positions[b] {
            let span = positions[b] - positions[a];
            let t = if span > 0.0 {
                (x - positions[a]) / span
            } else {
                0.0
            };
            weights[a] = 1.0 - t;
            weights[b] += t;
            break;
        }
    }
    weights
}

/// The weight of each sample for `point` on a plane: barycentric inside the Delaunay
/// triangle that holds it, and the nearest point of the hull's edge outside. One sample
/// takes everything, two blend along their line, and samples all on one line fall back to
/// that line.
pub fn weights_2d(positions: &[[f32; 2]], point: [f32; 2]) -> Vec<f32> {
    let count = positions.len();
    let mut weights = vec![0.0; count];
    if count == 0 {
        return weights;
    }
    if count == 1 || point.iter().any(|v| v.is_nan()) {
        weights[0] = 1.0;
        return weights;
    }
    let triangles = delaunay(positions);
    // (distance, edge length, shares): at equal distance the shorter edge wins, so a point on
    // a line of samples blends its two neighbours and not the line's ends.
    let mut nearest: Option<EdgeHit> = None;
    for triangle in &triangles {
        let [a, b, c] = triangle.map(|i| positions[i]);
        let (u, v, w) = barycentric(point, a, b, c);
        if u >= -1e-6 && v >= -1e-6 && w >= -1e-6 {
            weights[triangle[0]] = u.max(0.0);
            weights[triangle[1]] = v.max(0.0);
            weights[triangle[2]] = w.max(0.0);
            return normalized(weights);
        }
    }
    // Outside every triangle (or there are none): the closest point on any edge.
    let mut edges: Vec<[usize; 2]> = triangles
        .iter()
        .flat_map(|t| [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]])
        .collect();
    if edges.is_empty() {
        edges = (0..count)
            .flat_map(|a| (a + 1..count).map(move |b| [a, b]))
            .collect();
    }
    for [a, b] in edges {
        let (t, distance) = closest_on_segment(point, positions[a], positions[b]);
        let edge = sub(positions[b], positions[a]);
        let length = edge[0] * edge[0] + edge[1] * edge[1];
        let better = nearest.as_ref().is_none_or(|best| {
            distance < best.distance - 1e-9
                || (distance <= best.distance + 1e-9 && length < best.length)
        });
        if better {
            nearest = Some(EdgeHit {
                distance,
                length,
                shares: [(a, 1.0 - t), (b, t)],
            });
        }
    }
    if let Some(hit) = nearest {
        for (index, share) in hit.shares {
            weights[index] += share;
        }
    }
    normalized(weights)
}

/// The closest point found on an edge so far: how far it is, how long the edge is, and the
/// two samples' shares there.
struct EdgeHit {
    distance: f32,
    length: f32,
    shares: [(usize, f32); 2],
}

fn normalized(mut weights: Vec<f32>) -> Vec<f32> {
    let sum: f32 = weights.iter().sum();
    if sum > 0.0 {
        weights.iter_mut().for_each(|w| *w /= sum);
    } else if let Some(first) = weights.first_mut() {
        *first = 1.0;
    }
    weights
}

/// Every triangle whose circumcircle holds no other sample. Brute force: a blend space has a
/// handful of samples, and this runs when the weights are asked for, on a dozen points.
fn delaunay(points: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let count = points.len();
    let mut triangles = Vec::new();
    for a in 0..count {
        for b in a + 1..count {
            for c in b + 1..count {
                let (pa, pb, pc) = (points[a], points[b], points[c]);
                let area = cross(sub(pb, pa), sub(pc, pa));
                if area.abs() < 1e-9 {
                    continue;
                }
                let Some((centre, radius_squared)) = circumcircle(pa, pb, pc) else {
                    continue;
                };
                let empty = (0..count).filter(|&i| i != a && i != b && i != c).all(|i| {
                    let d = sub(points[i], centre);
                    d[0] * d[0] + d[1] * d[1] >= radius_squared - 1e-6
                });
                if empty {
                    triangles.push([a, b, c]);
                }
            }
        }
    }
    triangles
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn circumcircle(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> Option<([f32; 2], f32)> {
    let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    if d.abs() < 1e-12 {
        return None;
    }
    let sq = |p: [f32; 2]| p[0] * p[0] + p[1] * p[1];
    let x = (sq(a) * (b[1] - c[1]) + sq(b) * (c[1] - a[1]) + sq(c) * (a[1] - b[1])) / d;
    let y = (sq(a) * (c[0] - b[0]) + sq(b) * (a[0] - c[0]) + sq(c) * (b[0] - a[0])) / d;
    let r = sub(a, [x, y]);
    Some(([x, y], r[0] * r[0] + r[1] * r[1]))
}

fn barycentric(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> (f32, f32, f32) {
    let area = cross(sub(b, a), sub(c, a));
    let u = cross(sub(b, p), sub(c, p)) / area;
    let v = cross(sub(c, p), sub(a, p)) / area;
    (u, v, 1.0 - u - v)
}

/// How far along `a`-`b` the closest point to `p` is, and its squared distance.
fn closest_on_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let ab = sub(b, a);
    let length_squared = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if length_squared > 0.0 {
        let ap = sub(p, a);
        ((ap[0] * ab[0] + ap[1] * ab[1]) / length_squared).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let d = sub(p, [a[0] + ab[0] * t, a[1] + ab[1] * t]);
    (t, d[0] * d[0] + d[1] * d[1])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_blends_neighbours_and_clamps_at_the_ends() {
        // Idle at 0, walk at 1.5, run at 4, listed out of order on purpose.
        let positions = [4.0, 0.0, 1.5];
        assert_eq!(weights_1d(&positions, -1.0), [0.0, 1.0, 0.0]);
        assert_eq!(weights_1d(&positions, 9.0), [1.0, 0.0, 0.0]);
        assert_eq!(weights_1d(&positions, 0.75), [0.0, 0.5, 0.5]);
        let w = weights_1d(&positions, 2.75);
        assert!((w[0] - 0.5).abs() < 1e-6 && (w[2] - 0.5).abs() < 1e-6);
        assert!(weights_1d(&[], 1.0).is_empty());
    }

    #[test]
    fn a_plane_is_barycentric_inside_and_projects_outside() {
        // Forward, back, left, right, and idle in the middle: a strafe blend space.
        let positions = [[0.0, 1.0], [0.0, -1.0], [-1.0, 0.0], [1.0, 0.0], [0.0, 0.0]];
        let at = |p| weights_2d(&positions, p);
        assert_eq!(at([0.0, 0.0])[4], 1.0);
        let w = at([0.25, 0.25]);
        assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        assert!(
            (w[0] - 0.25).abs() < 1e-5 && (w[3] - 0.25).abs() < 1e-5,
            "{w:?}"
        );
        assert!((w[4] - 0.5).abs() < 1e-5);
        // Far beyond the forward-right edge: split between forward and right, nothing else.
        let w = at([5.0, 5.0]);
        assert!(
            (w[0] - 0.5).abs() < 1e-5 && (w[3] - 0.5).abs() < 1e-5,
            "{w:?}"
        );
        // Two samples, and three on one line, still answer.
        assert_eq!(
            weights_2d(&[[0.0, 0.0], [2.0, 0.0]], [0.5, 3.0]),
            [0.75, 0.25]
        );
        let line = weights_2d(&[[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]], [1.5, 0.0]);
        assert!((line[1] - 0.5).abs() < 1e-6 && (line[2] - 0.5).abs() < 1e-6);
    }
}
