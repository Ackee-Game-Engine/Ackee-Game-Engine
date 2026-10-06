//! The detail mesh: a finer triangulation of each polygon that follows the floor's height.
//!
//! A polygon's vertices are on the floor, but its plane is not: a flight of stairs is one
//! polygon whose corners are its top and bottom steps. Heights are sampled from the compact
//! heightfield along every edge (always from the same end, so two polygons sharing an edge
//! sample it the same way) and on a grid inside, and the samples that the current triangulation
//! misses by more than the allowed error are added one at a time, worst first, each time
//! re-triangulating with Bowyer and Watson's Delaunay algorithm.

use glam::{DVec2, Vec3};

use crate::compact::CompactHeightfield;

/// Most points in one polygon's detail mesh.
pub const MAX_DETAIL_VERTS: usize = 96;

/// A polygon's detail: its points (the polygon's own vertices first) and triangles over them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Detail {
    /// World-space points.
    pub verts: Vec<Vec3>,
    /// Counter-clockwise triangles (in x–z, x right, z up).
    pub tris: Vec<[u8; 3]>,
}

/// Heights from the compact heightfield, looked up in world space.
#[derive(Debug)]
pub struct HeightSampler<'a> {
    chf: &'a CompactHeightfield,
}

impl<'a> HeightSampler<'a> {
    /// Samples `chf`.
    pub fn new(chf: &'a CompactHeightfield) -> Self {
        Self { chf }
    }

    /// The floor height nearest `near_y` in the column under `(x, z)`, looking in a widening
    /// ring of columns when that one has none. `None` when nothing is within two cells.
    pub fn height(&self, x: f32, z: f32, near_y: f32) -> Option<f32> {
        let chf = self.chf;
        let cx = ((x - chf.bmin.x) / chf.cs).floor() as i32;
        let cz = ((z - chf.bmin.z) / chf.cs).floor() as i32;
        let near = ((near_y - chf.bmin.y) / chf.ch).round() as i32;
        for ring in 0..=2i32 {
            let mut best: Option<(i32, i32)> = None;
            for dz in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs() != ring && dz.abs() != ring {
                        continue;
                    }
                    let (nx, nz) = (cx + dx, cz + dz);
                    if nx < 0 || nz < 0 || nx >= chf.width || nz >= chf.depth {
                        continue;
                    }
                    for i in chf.column(nx, nz) {
                        let y = chf.spans[i].y as i32;
                        let d = (y - near).abs();
                        if d <= chf.walkable_climb.max(2) * 2 && best.is_none_or(|(bd, _)| d < bd) {
                            best = Some((d, y));
                        }
                    }
                }
            }
            if let Some((_, y)) = best {
                return Some(chf.bmin.y + y as f32 * chf.ch);
            }
        }
        None
    }
}

/// The height of the triangulated surface at `(x, z)`, or `None` outside it.
pub fn surface_height(verts: &[Vec3], tris: &[[u8; 3]], x: f32, z: f32) -> Option<f32> {
    for t in tris {
        let (a, b, c) = (
            verts[t[0] as usize],
            verts[t[1] as usize],
            verts[t[2] as usize],
        );
        if let Some(h) = height_in_triangle(a, b, c, x, z) {
            return Some(h);
        }
    }
    None
}

/// The height at `(x, z)` on triangle `a`, `b`, `c`, if the point is inside it (with a small
/// tolerance).
pub fn height_in_triangle(a: Vec3, b: Vec3, c: Vec3, x: f32, z: f32) -> Option<f32> {
    let v0 = (c.x - a.x, c.z - a.z);
    let v1 = (b.x - a.x, b.z - a.z);
    let v2 = (x - a.x, z - a.z);
    let denom = v0.0 * v1.1 - v0.1 * v1.0;
    if denom.abs() < 1e-12 {
        return None;
    }
    let u = (v1.1 * v2.0 - v1.0 * v2.1) / denom;
    let v = (v0.0 * v2.1 - v0.1 * v2.0) / denom;
    const EPS: f32 = 1e-4;
    if u >= -EPS && v >= -EPS && u + v <= 1.0 + EPS {
        Some(a.y + (c.y - a.y) * u + (b.y - a.y) * v)
    } else {
        None
    }
}

fn circumcircle(a: DVec2, b: DVec2, c: DVec2) -> Option<(DVec2, f64)> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
    if d.abs() < 1e-12 {
        return None;
    }
    let a2 = a.length_squared();
    let b2 = b.length_squared();
    let c2 = c.length_squared();
    let ux = (a2 * (b.y - c.y) + b2 * (c.y - a.y) + c2 * (a.y - b.y)) / d;
    let uy = (a2 * (c.x - b.x) + b2 * (a.x - c.x) + c2 * (b.x - a.x)) / d;
    let center = DVec2::new(ux, uy);
    Some((center, (a - center).length_squared()))
}

/// Delaunay triangles over `pts` (in x–z), counter-clockwise, by Bowyer–Watson.
pub fn delaunay(pts: &[DVec2]) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    let mut min = pts[0];
    let mut max = pts[0];
    for &p in pts {
        min = min.min(p);
        max = max.max(p);
    }
    // Work relative to the middle, so the arithmetic stays small.
    let mid = (min + max) * 0.5;
    let span = (max - min).max_element().max(1e-3);
    let mut all: Vec<DVec2> = pts.iter().map(|&p| p - mid).collect();
    let m = span * 64.0;
    all.push(DVec2::new(-3.0 * m, -3.0 * m));
    all.push(DVec2::new(3.0 * m, -3.0 * m));
    all.push(DVec2::new(0.0, 3.0 * m));
    let mut tris: Vec<([usize; 3], DVec2, f64)> = Vec::new();
    let st = [n, n + 1, n + 2];
    let (c, r) =
        circumcircle(all[st[0]], all[st[1]], all[st[2]]).expect("the super triangle is not flat");
    tris.push((st, c, r));
    let mut edges: Vec<(usize, usize)> = Vec::new();
    for pi in 0..n {
        let p = all[pi];
        edges.clear();
        let mut k = 0;
        while k < tris.len() {
            let (t, c, r) = tris[k];
            if (p - c).length_squared() < r * (1.0 - 1e-12) {
                for e in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    if let Some(pos) = edges.iter().position(|&(a, b)| a == e.1 && b == e.0) {
                        edges.remove(pos);
                    } else {
                        edges.push(e);
                    }
                }
                tris.remove(k);
            } else {
                k += 1;
            }
        }
        for &(a, b) in &edges {
            let mut t = [a, b, pi];
            let cr = (all[t[1]] - all[t[0]]).perp_dot(all[t[2]] - all[t[0]]);
            if cr < 0.0 {
                t.swap(0, 1);
            }
            if let Some((c, r)) = circumcircle(all[t[0]], all[t[1]], all[t[2]]) {
                tris.push((t, c, r));
            }
        }
    }
    tris.into_iter()
        .filter(|(t, ..)| t.iter().all(|&i| i < n))
        .map(|(t, ..)| t)
        .collect()
}

fn triangulate(verts: &[Vec3]) -> Vec<[u8; 3]> {
    let pts: Vec<DVec2> = verts
        .iter()
        .map(|v| DVec2::new(v.x as f64, v.z as f64))
        .collect();
    delaunay(&pts)
        .into_iter()
        .map(|t| [t[0] as u8, t[1] as u8, t[2] as u8])
        .collect()
}

/// Builds the detail of a convex, counter-clockwise polygon. With `sample_dist` zero it is a fan
/// over the polygon's own vertices.
pub fn build_detail(
    poly: &[Vec3],
    sampler: &HeightSampler<'_>,
    sample_dist: f32,
    max_error: f32,
) -> Detail {
    let n = poly.len();
    if sample_dist <= 0.0 || n < 3 {
        let tris = (1..n.saturating_sub(1))
            .map(|i| [0, i as u8, i as u8 + 1])
            .collect();
        return Detail {
            verts: poly.to_vec(),
            tris,
        };
    }
    // The polygon's corners first, then the edge samples that matter.
    let mut verts: Vec<Vec3> = poly.to_vec();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        let swapped = (b.x, b.z) < (a.x, a.z);
        let (p, q) = if swapped { (b, a) } else { (a, b) };
        let len = ((q.x - p.x).powi(2) + (q.z - p.z).powi(2)).sqrt();
        let steps = ((len / sample_dist).floor() as usize).clamp(1, 32);
        let mut samples: Vec<Vec3> = (0..=steps)
            .map(|k| {
                let t = k as f32 / steps as f32;
                let s = p + (q - p) * t;
                let y = sampler.height(s.x, s.z, s.y).unwrap_or(s.y);
                Vec3::new(s.x, y, s.z)
            })
            .collect();
        samples[0] = p;
        samples[steps] = q;
        // Keep the samples the straight edge misses by more than the error, worst first.
        let mut kept = vec![0usize, steps];
        loop {
            let mut worst: Option<(f32, usize, usize)> = None;
            for w in 0..kept.len() - 1 {
                let (ka, kb) = (kept[w], kept[w + 1]);
                for k in ka + 1..kb {
                    let t = (k - ka) as f32 / (kb - ka) as f32;
                    let y = samples[ka].y + (samples[kb].y - samples[ka].y) * t;
                    let e = (samples[k].y - y).abs();
                    if e > max_error && worst.is_none_or(|(we, ..)| e > we) {
                        worst = Some((e, w + 1, k));
                    }
                }
            }
            match worst {
                Some((_, at, k)) if verts.len() < MAX_DETAIL_VERTS => kept.insert(at, k),
                _ => break,
            }
        }
        let mut inner: Vec<usize> = kept[1..kept.len() - 1].to_vec();
        if swapped {
            inner.reverse();
        }
        for k in inner {
            verts.push(samples[k]);
        }
    }
    let mut tris = triangulate(&verts);

    // Interior samples on a grid, added worst first.
    let mut min = poly[0];
    let mut max = poly[0];
    for &p in poly {
        min = min.min(p);
        max = max.max(p);
    }
    let inset = sample_dist * 0.5;
    let inside = |x: f32, z: f32| {
        (0..n).all(|i| {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            let ex = b.x - a.x;
            let ez = b.z - a.z;
            let len = (ex * ex + ez * ez).sqrt().max(1e-6);
            // Distance to the left of the edge (inside for a counter-clockwise polygon).
            (ex * (z - a.z) - ez * (x - a.x)) / len >= inset
        })
    };
    let mut candidates: Vec<Vec3> = Vec::new();
    let cols = (((max.x - min.x) / sample_dist).ceil() as i32).clamp(0, 64);
    let rows = (((max.z - min.z) / sample_dist).ceil() as i32).clamp(0, 64);
    let mid_y = poly.iter().map(|p| p.y).sum::<f32>() / n as f32;
    for r in 0..=rows {
        for c in 0..=cols {
            let x = min.x + c as f32 * sample_dist;
            let z = min.z + r as f32 * sample_dist;
            if !inside(x, z) {
                continue;
            }
            let guess = surface_height(&verts, &tris, x, z).unwrap_or(mid_y);
            if let Some(y) = sampler.height(x, z, guess) {
                candidates.push(Vec3::new(x, y, z));
            }
        }
    }
    let mut used = vec![false; candidates.len()];
    while verts.len() < MAX_DETAIL_VERTS {
        let mut worst: Option<(f32, usize)> = None;
        for (k, c) in candidates.iter().enumerate() {
            if used[k] {
                continue;
            }
            let Some(h) = surface_height(&verts, &tris, c.x, c.z) else {
                continue;
            };
            let e = (c.y - h).abs();
            if e > max_error && worst.is_none_or(|(we, _)| e > we) {
                worst = Some((e, k));
            }
        }
        let Some((_, k)) = worst else { break };
        used[k] = true;
        verts.push(candidates[k]);
        tris = triangulate(&verts);
    }
    if tris.is_empty() {
        tris = (1..n - 1).map(|i| [0, i as u8, i as u8 + 1]).collect();
    }
    Detail { verts, tris }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AREA_WALKABLE;
    use crate::heightfield::Heightfield;

    #[test]
    fn delaunay_of_a_square_with_a_centre_is_four_triangles() {
        let pts = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 2.0),
            DVec2::new(0.0, 2.0),
            DVec2::new(1.0, 1.0),
        ];
        let tris = delaunay(&pts);
        assert_eq!(tris.len(), 4);
        for t in tris {
            let a = pts[t[0]];
            assert!((pts[t[1]] - a).perp_dot(pts[t[2]] - a) > 0.0);
        }
    }

    #[test]
    fn a_flat_polygon_needs_no_extra_points() {
        let mut hf = Heightfield::new(10, 10, Vec3::ZERO, Vec3::new(10.0, 10.0, 10.0), 1.0, 0.5);
        for z in 0..10 {
            for x in 0..10 {
                hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
            }
        }
        let chf = CompactHeightfield::build(&hf, 4, 2, 0);
        let poly = [
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(9.0, 1.0, 1.0),
            Vec3::new(9.0, 1.0, 9.0),
            Vec3::new(1.0, 1.0, 9.0),
        ];
        let d = build_detail(&poly, &HeightSampler::new(&chf), 2.0, 0.25);
        assert_eq!(d.verts.len(), 4);
        assert_eq!(d.tris.len(), 2);
        assert_eq!(surface_height(&d.verts, &d.tris, 5.0, 5.0), Some(1.0));
    }

    #[test]
    fn detail_follows_a_step_inside_the_polygon() {
        // A floor at 1 m with a raised middle strip at 2 m that the polygon's corners miss.
        let mut hf = Heightfield::new(12, 12, Vec3::ZERO, Vec3::new(12.0, 10.0, 12.0), 1.0, 0.5);
        for z in 0..12 {
            for x in 0..12 {
                let top = if (5..7).contains(&x) { 4 } else { 2 };
                hf.add_span(x, z, 0, top, AREA_WALKABLE, 1);
            }
        }
        let chf = CompactHeightfield::build(&hf, 4, 4, 0);
        let poly = [
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(11.0, 1.0, 1.0),
            Vec3::new(11.0, 1.0, 11.0),
            Vec3::new(1.0, 1.0, 11.0),
        ];
        let d = build_detail(&poly, &HeightSampler::new(&chf), 1.0, 0.25);
        assert!(d.verts.len() > 4);
        let h = surface_height(&d.verts, &d.tris, 6.0, 6.0).unwrap();
        assert!((h - 2.0).abs() < 0.3, "{h}");
        let h = surface_height(&d.verts, &d.tris, 2.5, 6.0).unwrap();
        assert!((h - 1.0).abs() < 0.3, "{h}");
    }
}
