//! A closed mesh cut by a plane, the cut capped: the step every fracture pattern is made of.
//!
//! The mesh is a soup of triangles with their attributes, so a cut only has to clip
//! triangles. The cut leaves the kept triangles' edges on the plane, which are chained
//! into rings and triangulated into the cap. Two triangles that share an edge compute the
//! point where the plane crosses it from the edge's endpoints in the same order, so the rings
//! close exactly. A plane that would pass within a hair of a vertex is moved by a hair, so no
//! vertex lies on it and every ring is made of crossing points only.

use std::collections::HashMap;

use crate::math::{V3, cross, dot, lerp, plane_basis, scale, sub};
use crate::triangulate::{P2, triangulate};

/// A corner of a triangle in the soup.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vert {
    pub p: V3,
    pub n: V3,
    pub uv: [f64; 2],
}

/// A triangle, counter-clockwise from outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tri {
    pub v: [Vert; 3],
    /// Made by a cut: drawn with the interior material.
    pub interior: bool,
}

impl Tri {
    pub fn area(&self) -> f64 {
        let e = cross(sub(self.v[1].p, self.v[0].p), sub(self.v[2].p, self.v[0].p));
        dot(e, e).sqrt() / 2.0
    }

    pub fn centroid(&self) -> V3 {
        scale(
            [
                self.v[0].p[0] + self.v[1].p[0] + self.v[2].p[0],
                self.v[0].p[1] + self.v[1].p[1] + self.v[2].p[1],
                self.v[0].p[2] + self.v[1].p[2] + self.v[2].p[2],
            ],
            1.0 / 3.0,
        )
    }

    /// The face's normal from its winding (not the corners' shading normals).
    pub fn face_normal(&self) -> V3 {
        crate::math::normalize(cross(
            sub(self.v[1].p, self.v[0].p),
            sub(self.v[2].p, self.v[0].p),
        ))
    }
}

/// The volume a closed soup encloses (the divergence theorem over its triangles).
pub fn volume(tris: &[Tri]) -> f64 {
    tris.iter()
        .map(|t| dot(t.v[0].p, cross(t.v[1].p, t.v[2].p)) / 6.0)
        .sum()
}

/// The centre of the volume a closed soup encloses.
pub fn centroid(tris: &[Tri]) -> V3 {
    let mut sum = [0.0; 3];
    let mut total = 0.0;
    for t in tris {
        let (a, b, c) = (t.v[0].p, t.v[1].p, t.v[2].p);
        let v = dot(a, cross(b, c)) / 6.0;
        total += v;
        for k in 0..3 {
            sum[k] += v * (a[k] + b[k] + c[k]) / 4.0;
        }
    }
    if total.abs() < 1e-18 {
        let n = (tris.len() * 3).max(1) as f64;
        let mut mean = [0.0; 3];
        for t in tris {
            for v in &t.v {
                for k in 0..3 {
                    mean[k] += v.p[k] / n;
                }
            }
        }
        return mean;
    }
    scale(sum, 1.0 / total)
}

/// A plane `n · x = d`; a cut keeps the side `n · x <= d`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    pub n: V3,
    pub d: f64,
}

impl Plane {
    pub fn flipped(self) -> Self {
        Self {
            n: scale(self.n, -1.0),
            d: -self.d,
        }
    }

    pub fn distance(&self, p: V3) -> f64 {
        dot(self.n, p) - self.d
    }
}

/// How close to the plane a vertex may lie before the plane is moved off it.
const EPS: f64 = 1e-9;

/// Moves `plane` by a hair until no vertex of `tris` lies on it. Both sides of a cut must use
/// the plane this returns, so the two halves meet.
pub fn settle(tris: &[Tri], plane: Plane) -> Plane {
    let mut plane = plane;
    for step in 0..16 {
        let near = tris
            .iter()
            .flat_map(|t| t.v.iter())
            .any(|v| plane.distance(v.p).abs() <= EPS);
        if !near {
            break;
        }
        plane.d += EPS * 4.0 * f64::from(step + 1);
    }
    plane
}

/// A total order on positions, so an edge is always crossed from the same end.
fn position_key(p: V3) -> [u64; 3] {
    [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()]
}

fn crossing(a: &Vert, sa: f64, b: &Vert, sb: f64) -> Vert {
    // From the endpoint that sorts first, whichever triangle asks.
    let (p, sp, q, sq) = if position_key(a.p) <= position_key(b.p) {
        (a, sa, b, sb)
    } else {
        (b, sb, a, sa)
    };
    let t = sp / (sp - sq);
    Vert {
        p: lerp(p.p, q.p, t),
        n: crate::math::normalize(lerp(p.n, q.n, t)),
        uv: [
            p.uv[0] + (q.uv[0] - p.uv[0]) * t,
            p.uv[1] + (q.uv[1] - p.uv[1]) * t,
        ],
    }
}

/// What a cut gives: the kept triangles and the cap.
#[derive(Debug, Clone, Default)]
pub struct Cut {
    pub tris: Vec<Tri>,
    /// How many of `tris` (at the end) are the cap.
    pub cap: usize,
}

/// Cuts a closed soup by `plane` (already [`settle`]d), keeping `n · x <= d`, and caps the cut
/// with interior triangles whose texture coordinates are the plane's, `uv_scale` per metre.
pub fn cut(tris: &[Tri], plane: Plane, uv_scale: f64) -> Cut {
    let mut kept = Vec::with_capacity(tris.len());
    // Edges of the cap, each from where the kept surface's boundary arrives to where it left
    // (the boundary reversed), as positions.
    let mut segments: Vec<(Vert, Vert)> = Vec::new();
    for tri in tris {
        let s = [
            plane.distance(tri.v[0].p),
            plane.distance(tri.v[1].p),
            plane.distance(tri.v[2].p),
        ];
        let inside = s.iter().filter(|x| **x <= 0.0).count();
        if inside == 3 {
            kept.push(*tri);
            continue;
        }
        if inside == 0 {
            continue;
        }
        // Sutherland–Hodgman over the triangle, marking which points are on the plane.
        let mut poly: Vec<(Vert, bool)> = Vec::with_capacity(4);
        for i in 0..3 {
            let j = (i + 1) % 3;
            let (a, b) = (&tri.v[i], &tri.v[j]);
            if s[i] <= 0.0 {
                poly.push((*a, false));
            }
            if (s[i] <= 0.0) != (s[j] <= 0.0) {
                poly.push((crossing(a, s[i], b, s[j]), true));
            }
        }
        if poly.len() < 3 {
            continue;
        }
        for k in 0..poly.len() {
            let (a, on_a) = poly[k];
            let (b, on_b) = poly[(k + 1) % poly.len()];
            if on_a && on_b {
                // The kept surface's boundary runs a -> b; the cap runs b -> a.
                segments.push((b, a));
            }
        }
        for k in 1..poly.len() - 1 {
            kept.push(Tri {
                v: [poly[0].0, poly[k].0, poly[k + 1].0],
                interior: tri.interior,
            });
        }
    }
    let cap = cap(&segments, plane, uv_scale);
    let count = cap.len();
    kept.extend(cap);
    Cut {
        tris: kept,
        cap: count,
    }
}

/// Chains the cut's edges into rings and triangulates them.
fn cap(segments: &[(Vert, Vert)], plane: Plane, uv_scale: f64) -> Vec<Tri> {
    if segments.is_empty() {
        return Vec::new();
    }
    let mut by_start: HashMap<[u64; 3], Vec<usize>> = HashMap::new();
    for (i, (a, _)) in segments.iter().enumerate() {
        by_start.entry(position_key(a.p)).or_default().push(i);
    }
    let mut used = vec![false; segments.len()];
    let mut points: Vec<V3> = Vec::new();
    let mut rings: Vec<Vec<usize>> = Vec::new();
    for start in 0..segments.len() {
        if used[start] {
            continue;
        }
        let mut ring = Vec::new();
        let mut current = start;
        let first = position_key(segments[start].0.p);
        loop {
            used[current] = true;
            ring.push(points.len());
            points.push(segments[current].0.p);
            let end = position_key(segments[current].1.p);
            if end == first {
                break;
            }
            let next = by_start
                .get(&end)
                .and_then(|list| list.iter().copied().find(|&i| !used[i]));
            match next {
                Some(next) => current = next,
                None => {
                    // An open chain: the mesh was not closed here. Drop it.
                    ring.clear();
                    break;
                }
            }
        }
        if ring.len() >= 3 {
            rings.push(ring);
        }
    }
    let (u, v) = plane_basis(plane.n);
    let flat: Vec<P2> = points.iter().map(|p| [dot(*p, u), dot(*p, v)]).collect();
    triangulate(&flat, &rings)
        .into_iter()
        .map(|[a, b, c]| {
            let corner = |i: usize| Vert {
                p: points[i],
                n: plane.n,
                uv: [flat[i][0] * uv_scale, flat[i][1] * uv_scale],
            };
            Tri {
                v: [corner(a), corner(b), corner(c)],
                interior: true,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A closed box, counter-clockwise from outside.
    pub fn cuboid(half: V3) -> Vec<Tri> {
        let [x, y, z] = half;
        let c = |sx: f64, sy: f64, sz: f64| [sx * x, sy * y, sz * z];
        let faces: [([V3; 4], V3); 6] = [
            (
                [
                    c(1., -1., -1.),
                    c(1., 1., -1.),
                    c(1., 1., 1.),
                    c(1., -1., 1.),
                ],
                [1., 0., 0.],
            ),
            (
                [
                    c(-1., -1., 1.),
                    c(-1., 1., 1.),
                    c(-1., 1., -1.),
                    c(-1., -1., -1.),
                ],
                [-1., 0., 0.],
            ),
            (
                [
                    c(-1., 1., -1.),
                    c(-1., 1., 1.),
                    c(1., 1., 1.),
                    c(1., 1., -1.),
                ],
                [0., 1., 0.],
            ),
            (
                [
                    c(-1., -1., 1.),
                    c(-1., -1., -1.),
                    c(1., -1., -1.),
                    c(1., -1., 1.),
                ],
                [0., -1., 0.],
            ),
            (
                [
                    c(-1., -1., 1.),
                    c(1., -1., 1.),
                    c(1., 1., 1.),
                    c(-1., 1., 1.),
                ],
                [0., 0., 1.],
            ),
            (
                [
                    c(1., -1., -1.),
                    c(-1., -1., -1.),
                    c(-1., 1., -1.),
                    c(1., 1., -1.),
                ],
                [0., 0., -1.],
            ),
        ];
        let mut tris = Vec::new();
        for (q, n) in faces {
            let vert = |p: V3| Vert {
                p,
                n,
                uv: [0.0, 0.0],
            };
            tris.push(Tri {
                v: [vert(q[0]), vert(q[1]), vert(q[2])],
                interior: false,
            });
            tris.push(Tri {
                v: [vert(q[0]), vert(q[2]), vert(q[3])],
                interior: false,
            });
        }
        tris
    }

    #[test]
    fn a_box_cut_in_two_keeps_its_volume() {
        let cube = cuboid([1.0, 1.0, 1.0]);
        assert!((volume(&cube) - 8.0).abs() < 1e-12);
        let plane = settle(
            &cube,
            Plane {
                n: crate::math::normalize([0.3, 1.0, 0.2]),
                d: 0.17,
            },
        );
        let below = cut(&cube, plane, 1.0);
        let above = cut(&cube, plane.flipped(), 1.0);
        assert!(below.cap > 0 && above.cap > 0);
        let total = volume(&below.tris) + volume(&above.tris);
        assert!((total - 8.0).abs() < 1e-9, "{total}");
        assert!(volume(&below.tris) > 0.0 && volume(&above.tris) > 0.0);
        // The caps face out of their halves.
        let cap_normal = below.tris.last().unwrap().face_normal();
        assert!(dot(cap_normal, plane.n) > 0.99);
    }

    #[test]
    fn a_plane_through_a_corner_is_moved_off_it() {
        let cube = cuboid([1.0, 1.0, 1.0]);
        let plane = settle(
            &cube,
            Plane {
                n: [1.0, 0.0, 0.0],
                d: 1.0,
            },
        );
        assert!(plane.d > 1.0);
        let all = cut(&cube, plane, 1.0);
        assert_eq!(all.tris.len(), 12, "the whole box is kept, uncapped");
    }
}
