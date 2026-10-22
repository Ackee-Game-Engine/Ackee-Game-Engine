//! Polygons on a cutting plane into triangles: ear clipping, with holes joined to their outer
//! ring by a bridge first (Eberly, "Triangulation by Ear Clipping").
//!
//! A cut through a mesh leaves rings on the plane: counter-clockwise outer rings and clockwise
//! holes inside them. Every ring is closed and simple when the mesh is; a ring that is not still
//! comes out as triangles, by clipping its most convex corner when no ear is left, so a damaged
//! mesh gives a cap with a crease rather than a hole.

pub type P2 = [f64; 2];

fn cross(o: P2, a: P2, b: P2) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Twice the signed area: positive for counter-clockwise.
pub fn signed_area(ring: &[P2]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum()
}

/// Whether `p` is inside `ring` (even-odd).
pub fn contains(ring: &[P2], p: P2) -> bool {
    let mut inside = false;
    let n = ring.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0];
            if p[0] < x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

fn in_triangle(p: P2, a: P2, b: P2, c: P2) -> bool {
    let d1 = cross(a, b, p);
    let d2 = cross(b, c, p);
    let d3 = cross(c, a, p);
    // Strictly inside, or on an edge: a vertex on the triangle's edge blocks the ear too.
    d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0
}

/// Joins `hole` (clockwise) into `outer` (counter-clockwise, as indices into `points`) by a
/// bridge from the hole's rightmost vertex to a vertex of the outer ring it can see.
fn bridge(points: &[P2], outer: &mut Vec<usize>, hole: &[usize]) {
    let (hi, &m) = hole
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| {
            let (pa, pb) = (points[**a], points[**b]);
            pa[0].total_cmp(&pb[0]).then(pb[1].total_cmp(&pa[1]))
        })
        .expect("a hole has vertices");
    let pm = points[m];
    // The nearest edge of the outer ring the ray from M to +x meets.
    let n = outer.len();
    let mut best: Option<(f64, usize)> = None;
    for i in 0..n {
        let (a, b) = (points[outer[i]], points[outer[(i + 1) % n]]);
        if (a[1] > pm[1]) == (b[1] > pm[1]) && a[1] != pm[1] && b[1] != pm[1] {
            continue;
        }
        if (a[1] - b[1]).abs() < f64::EPSILON {
            continue;
        }
        let t = (pm[1] - a[1]) / (b[1] - a[1]);
        if !(0.0..=1.0).contains(&t) {
            continue;
        }
        let x = a[0] + t * (b[0] - a[0]);
        if x < pm[0] {
            continue;
        }
        // The edge's endpoint with the larger x is the candidate.
        let candidate = if a[0] > b[0] { i } else { (i + 1) % n };
        if best.is_none_or(|(bx, _)| x < bx) {
            best = Some((x, candidate));
        }
    }
    let mut visible = match best {
        Some((_, candidate)) => candidate,
        // No edge to the right: join to the nearest outer vertex.
        None => (0..n)
            .min_by(|&a, &b| {
                let (pa, pb) = (points[outer[a]], points[outer[b]]);
                let da = (pa[0] - pm[0]).powi(2) + (pa[1] - pm[1]).powi(2);
                let db = (pb[0] - pm[0]).powi(2) + (pb[1] - pm[1]).powi(2);
                da.total_cmp(&db)
            })
            .expect("an outer ring has vertices"),
    };
    // A reflex vertex inside the triangle (M, I, P) would block the bridge: take the one
    // closest in angle to the ray.
    let pv = points[outer[visible]];
    let mut best_angle = f64::INFINITY;
    for i in 0..n {
        let p = points[outer[i]];
        let prev = points[outer[(i + n - 1) % n]];
        let next = points[outer[(i + 1) % n]];
        let reflex = cross(prev, p, next) < 0.0;
        if !reflex || i == visible || p[0] < pm[0] {
            continue;
        }
        let ray_end = [pv[0].max(pm[0]) + 1.0, pm[1]];
        let inside = in_triangle(p, pm, ray_end, pv) || in_triangle(p, pm, pv, ray_end);
        if inside {
            let angle = (p[1] - pm[1]).abs().atan2(p[0] - pm[0]);
            if angle < best_angle {
                best_angle = angle;
                visible = i;
            }
        }
    }
    // outer[..=visible], then the hole from M round to M, then outer[visible] again.
    let mut joined = Vec::with_capacity(outer.len() + hole.len() + 2);
    joined.extend_from_slice(&outer[..=visible]);
    for k in 0..=hole.len() {
        joined.push(hole[(hi + k) % hole.len()]);
    }
    joined.push(outer[visible]);
    joined.extend_from_slice(&outer[visible + 1..]);
    *outer = joined;
}

/// Ear-clips one simple ring (counter-clockwise indices into `points`).
fn clip_ears(points: &[P2], ring: &[usize], out: &mut Vec<[usize; 3]>) {
    let mut ring: Vec<usize> = ring.to_vec();
    while ring.len() > 3 {
        let n = ring.len();
        let mut clipped = false;
        for i in 0..n {
            let (ia, ib, ic) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            let (a, b, c) = (points[ia], points[ib], points[ic]);
            if cross(a, b, c) <= 0.0 {
                continue;
            }
            let blocked = ring.iter().any(|&j| {
                let p = points[j];
                j != ia
                    && j != ib
                    && j != ic
                    && p != a
                    && p != b
                    && p != c
                    && in_triangle(p, a, b, c)
            });
            if !blocked {
                out.push([ia, ib, ic]);
                ring.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // No ear: the ring is not simple. Clip its most convex corner and go on.
            let n = ring.len();
            let i = (0..n)
                .max_by(|&x, &y| {
                    let cx = cross(
                        points[ring[(x + n - 1) % n]],
                        points[ring[x]],
                        points[ring[(x + 1) % n]],
                    );
                    let cy = cross(
                        points[ring[(y + n - 1) % n]],
                        points[ring[y]],
                        points[ring[(y + 1) % n]],
                    );
                    cx.total_cmp(&cy)
                })
                .expect("more than three");
            out.push([ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]]);
            ring.remove(i);
        }
    }
    if ring.len() == 3 {
        out.push([ring[0], ring[1], ring[2]]);
    }
}

/// Triangulates rings on a plane: counter-clockwise outer rings with the clockwise holes inside
/// them. Returns triangles as indices into `points`, counter-clockwise.
pub fn triangulate(points: &[P2], rings: &[Vec<usize>]) -> Vec<[usize; 3]> {
    let area = |ring: &Vec<usize>| {
        let pts: Vec<P2> = ring.iter().map(|&i| points[i]).collect();
        signed_area(&pts)
    };
    let mut outers: Vec<(Vec<usize>, f64)> = Vec::new();
    let mut holes: Vec<Vec<usize>> = Vec::new();
    for ring in rings.iter().filter(|r| r.len() >= 3) {
        let a = area(ring);
        if a > 0.0 {
            outers.push((ring.clone(), a));
        } else if a < 0.0 {
            holes.push(ring.clone());
        }
    }
    // Each hole goes in the smallest outer ring that holds it.
    let mut assigned: Vec<Vec<Vec<usize>>> = vec![Vec::new(); outers.len()];
    for hole in holes {
        let probe = points[hole[0]];
        let owner = outers
            .iter()
            .enumerate()
            .filter(|(_, (ring, _))| {
                let pts: Vec<P2> = ring.iter().map(|&i| points[i]).collect();
                contains(&pts, probe)
            })
            .min_by(|(_, (_, a)), (_, (_, b))| a.total_cmp(b))
            .map(|(i, _)| i);
        if let Some(owner) = owner {
            assigned[owner].push(hole);
        }
    }
    let mut out = Vec::new();
    for ((mut outer, _), mut holes) in outers.into_iter().zip(assigned) {
        // Rightmost holes first, as the bridges must not cross.
        holes.sort_by(|a, b| {
            let max = |h: &Vec<usize>| {
                h.iter()
                    .map(|&i| points[i][0])
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            max(b).total_cmp(&max(a))
        });
        for hole in &holes {
            bridge(points, &mut outer, hole);
        }
        clip_ears(points, &outer, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total_area(points: &[P2], tris: &[[usize; 3]]) -> f64 {
        tris.iter()
            .map(|t| cross(points[t[0]], points[t[1]], points[t[2]]) / 2.0)
            .sum()
    }

    #[test]
    fn a_square_with_a_hole_keeps_its_area() {
        let points = vec![
            [0.0, 0.0],
            [4.0, 0.0],
            [4.0, 4.0],
            [0.0, 4.0],
            // A clockwise hole.
            [1.0, 1.0],
            [1.0, 3.0],
            [3.0, 3.0],
            [3.0, 1.0],
        ];
        let tris = triangulate(&points, &[vec![0, 1, 2, 3], vec![4, 5, 6, 7]]);
        assert!((total_area(&points, &tris) - 12.0).abs() < 1e-9);
        assert!(
            tris.iter()
                .all(|t| cross(points[t[0]], points[t[1]], points[t[2]]) >= 0.0)
        );
    }

    #[test]
    fn a_concave_ring_is_clipped_into_ears() {
        // An L.
        let points = vec![
            [0.0, 0.0],
            [3.0, 0.0],
            [3.0, 1.0],
            [1.0, 1.0],
            [1.0, 3.0],
            [0.0, 3.0],
        ];
        let tris = triangulate(&points, &[vec![0, 1, 2, 3, 4, 5]]);
        assert_eq!(tris.len(), 4);
        assert!((total_area(&points, &tris) - 5.0).abs() < 1e-9);
    }
}
