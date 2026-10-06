//! Convex polygons from contours: ear clipping, then greedy merging of triangles into polygons
//! of up to [`MAX_VERTS_PER_POLY`] vertices.
//!
//! Polygons are counter-clockwise in the x–z plane (x right, z up). Vertices are welded across
//! contours by position (within two cells of height), so neighbouring polygons share vertex
//! indices along their common edges and adjacency is a lookup of reversed edges.

use std::collections::HashMap;

use crate::config::MAX_VERTS_PER_POLY;
use crate::contours::Contour;

/// No neighbour across the edge.
pub const NO_NEIGHBOUR: u16 = 0;
/// Set on a neighbour value that is a portal to the tile on `side` (the low bits).
pub const PORTAL: u16 = 0x8000;
/// Portal sides: +x, +z, -x, -z.
pub const SIDE_PX: u16 = 0;
/// See [`SIDE_PX`].
pub const SIDE_PZ: u16 = 1;
/// See [`SIDE_PX`].
pub const SIDE_NX: u16 = 2;
/// See [`SIDE_PX`].
pub const SIDE_NZ: u16 = 3;

/// A polygon over the mesh's vertices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Poly {
    /// Vertex indices, counter-clockwise.
    pub verts: Vec<u32>,
    /// Per edge (from `verts[i]` to `verts[i + 1]`): [`NO_NEIGHBOUR`], a polygon index plus one,
    /// or [`PORTAL`] with a side.
    pub neis: Vec<u16>,
    /// The area.
    pub area: u8,
    /// The region it came from.
    pub region: u16,
}

/// The polygons of a tile, in grid coordinates (border included).
#[derive(Debug, Clone, Default)]
pub struct PolyMesh {
    /// Grid x, floor height in cells, grid z.
    pub verts: Vec<[i32; 3]>,
    /// The polygons.
    pub polys: Vec<Poly>,
}

type P2 = (i64, i64);

fn cross(a: P2, b: P2, c: P2) -> i64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

/// Whether `p` is inside or on the triangle `a`, `b`, `c` (counter-clockwise).
fn in_triangle(a: P2, b: P2, c: P2, p: P2) -> bool {
    cross(a, b, p) >= 0 && cross(b, c, p) >= 0 && cross(c, a, p) >= 0
}

/// Ear-clips a counter-clockwise polygon, taking the ear with the shortest diagonal each time.
/// Returns triangles as indices into `pts`; degenerate leftovers are dropped.
pub fn triangulate(pts: &[P2]) -> Vec<[usize; 3]> {
    let mut idx: Vec<usize> = (0..pts.len()).collect();
    let mut tris = Vec::with_capacity(pts.len().saturating_sub(2));
    while idx.len() > 3 {
        let m = idx.len();
        let mut best: Option<(i64, usize)> = None;
        for k in 0..m {
            let i0 = idx[(k + m - 1) % m];
            let i1 = idx[k];
            let i2 = idx[(k + 1) % m];
            let (a, b, c) = (pts[i0], pts[i1], pts[i2]);
            if cross(a, b, c) <= 0 {
                continue;
            }
            let blocked = idx.iter().any(|&j| {
                let p = pts[j];
                p != a && p != b && p != c && in_triangle(a, b, c, p)
            });
            if blocked {
                continue;
            }
            let d = (c.0 - a.0).pow(2) + (c.1 - a.1).pow(2);
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, k));
            }
        }
        match best {
            Some((_, k)) => {
                let m = idx.len();
                tris.push([idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]]);
                idx.remove(k);
            }
            None => {
                // No ear: drop a vertex that makes no turn, or give up on what is left.
                let m = idx.len();
                let flat = (0..m).find(|&k| {
                    cross(
                        pts[idx[(k + m - 1) % m]],
                        pts[idx[k]],
                        pts[idx[(k + 1) % m]],
                    ) == 0
                });
                match flat {
                    Some(k) => {
                        idx.remove(k);
                    }
                    None => return tris,
                }
            }
        }
    }
    if idx.len() == 3 && cross(pts[idx[0]], pts[idx[1]], pts[idx[2]]) > 0 {
        tris.push([idx[0], idx[1], idx[2]]);
    }
    tris
}

fn convex(poly: &[u32], verts: &[[i32; 3]]) -> bool {
    let n = poly.len();
    (0..n).all(|i| {
        let a = verts[poly[(i + n - 1) % n] as usize];
        let b = verts[poly[i] as usize];
        let c = verts[poly[(i + 1) % n] as usize];
        cross(
            (a[0] as i64, a[2] as i64),
            (b[0] as i64, b[2] as i64),
            (c[0] as i64, c[2] as i64),
        ) > 0
    })
}

/// `pa` and `pb` joined across their shared edge `ea` (of `pa`) and `eb` (of `pb`).
fn joined(pa: &[u32], ea: usize, pb: &[u32], eb: usize) -> Vec<u32> {
    let na = pa.len();
    let nb = pb.len();
    let mut out = Vec::with_capacity(na + nb - 2);
    for k in 0..na {
        out.push(pa[(ea + 1 + k) % na]);
    }
    for k in 0..nb - 2 {
        out.push(pb[(eb + 2 + k) % nb]);
    }
    out
}

/// Merges triangles into convex polygons of at most `nvp` vertices, joining across the longest
/// shared edge first.
pub fn merge_polys(polys: &mut Vec<Vec<u32>>, verts: &[[i32; 3]], nvp: usize) {
    loop {
        let mut edges: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
        for (p, poly) in polys.iter().enumerate() {
            let n = poly.len();
            for e in 0..n {
                edges.insert((poly[e], poly[(e + 1) % n]), (p, e));
            }
        }
        let mut best: Option<(i64, usize, usize, usize, usize)> = None;
        for (pa, poly) in polys.iter().enumerate() {
            let n = poly.len();
            for ea in 0..n {
                let (va, vb) = (poly[ea], poly[(ea + 1) % n]);
                let Some(&(pb, eb)) = edges.get(&(vb, va)) else {
                    continue;
                };
                if pb <= pa || n + polys[pb].len() - 2 > nvp {
                    continue;
                }
                let a = verts[va as usize];
                let b = verts[vb as usize];
                let len2 = ((a[0] - b[0]) as i64).pow(2) + ((a[2] - b[2]) as i64).pow(2);
                if best.is_some_and(|(bl, ..)| len2 <= bl) {
                    continue;
                }
                let merged = joined(poly, ea, &polys[pb], eb);
                if convex(&merged, verts) {
                    best = Some((len2, pa, ea, pb, eb));
                }
            }
        }
        let Some((_, pa, ea, pb, eb)) = best else {
            return;
        };
        let merged = joined(&polys[pa], ea, &polys[pb], eb);
        polys[pa] = merged;
        polys.remove(pb);
    }
}

/// Builds the tile's polygons from its contours. `border` is the tile's border in cells, and
/// `width` and `depth` the grid's size, for finding the edges that are portals to other tiles.
pub fn build_poly_mesh(contours: &[Contour], border: i32, width: i32, depth: i32) -> PolyMesh {
    let mut mesh = PolyMesh::default();
    let mut weld: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    let mut add_vertex = |mesh: &mut PolyMesh, v: [i32; 3]| -> u32 {
        let list = weld.entry((v[0], v[2])).or_default();
        for &i in list.iter() {
            if (mesh.verts[i as usize][1] - v[1]).abs() <= 2 {
                return i;
            }
        }
        let i = mesh.verts.len() as u32;
        mesh.verts.push(v);
        list.push(i);
        i
    };

    for c in contours {
        // Contours are clockwise; polygons are counter-clockwise.
        let ring: Vec<[i32; 4]> = c.verts.iter().rev().copied().collect();
        let pts: Vec<P2> = ring.iter().map(|v| (v[0] as i64, v[2] as i64)).collect();
        let ids: Vec<u32> = ring
            .iter()
            .map(|v| add_vertex(&mut mesh, [v[0], v[1], v[2]]))
            .collect();
        let mut polys: Vec<Vec<u32>> = triangulate(&pts)
            .into_iter()
            .map(|t| vec![ids[t[0]], ids[t[1]], ids[t[2]]])
            .filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
            .collect();
        merge_polys(&mut polys, &mesh.verts, MAX_VERTS_PER_POLY);
        for verts in polys {
            let n = verts.len();
            mesh.polys.push(Poly {
                verts,
                neis: vec![NO_NEIGHBOUR; n],
                area: c.area,
                region: c.region,
            });
        }
    }

    // Adjacency across shared edges, then portals along the tile's sides.
    let mut edges: HashMap<(u32, u32), usize> = HashMap::new();
    for (p, poly) in mesh.polys.iter().enumerate() {
        let n = poly.verts.len();
        for e in 0..n {
            edges
                .entry((poly.verts[e], poly.verts[(e + 1) % n]))
                .or_insert(p);
        }
    }
    let (x_lo, x_hi, z_lo, z_hi) = (border, width - border, border, depth - border);
    for p in 0..mesh.polys.len() {
        let n = mesh.polys[p].verts.len();
        for e in 0..n {
            let va = mesh.polys[p].verts[e];
            let vb = mesh.polys[p].verts[(e + 1) % n];
            if let Some(&q) = edges.get(&(vb, va))
                && q != p
            {
                mesh.polys[p].neis[e] = q as u16 + 1;
                continue;
            }
            let a = mesh.verts[va as usize];
            let b = mesh.verts[vb as usize];
            let side = if a[0] == x_lo && b[0] == x_lo {
                Some(SIDE_NX)
            } else if a[0] == x_hi && b[0] == x_hi {
                Some(SIDE_PX)
            } else if a[2] == z_lo && b[2] == z_lo {
                Some(SIDE_NZ)
            } else if a[2] == z_hi && b[2] == z_hi {
                Some(SIDE_PZ)
            } else {
                None
            };
            if let Some(side) = side {
                mesh.polys[p].neis[e] = PORTAL | side;
            }
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area2(pts: &[P2], t: [usize; 3]) -> i64 {
        cross(pts[t[0]], pts[t[1]], pts[t[2]])
    }

    #[test]
    fn a_square_is_two_triangles() {
        let pts = [(0, 0), (4, 0), (4, 4), (0, 4)];
        let tris = triangulate(&pts);
        assert_eq!(tris.len(), 2);
        assert_eq!(tris.iter().map(|&t| area2(&pts, t)).sum::<i64>(), 32);
    }

    #[test]
    fn an_l_shape_triangulates_without_leaving_it() {
        let pts = [(0, 0), (6, 0), (6, 2), (2, 2), (2, 6), (0, 6)];
        let tris = triangulate(&pts);
        assert_eq!(tris.len(), 4);
        // Total area of the L is 6*2 + 2*4 = 20, doubled 40.
        assert_eq!(tris.iter().map(|&t| area2(&pts, t)).sum::<i64>(), 40);
        assert!(tris.iter().all(|&t| area2(&pts, t) > 0));
    }

    #[test]
    fn collinear_points_on_an_edge_are_kept_as_corners() {
        let pts = [(0, 0), (2, 0), (4, 0), (4, 4), (0, 4)];
        let tris = triangulate(&pts);
        assert_eq!(tris.iter().map(|&t| area2(&pts, t)).sum::<i64>(), 32);
        assert!(tris.iter().any(|t| t.contains(&1)));
    }

    #[test]
    fn triangles_merge_into_one_convex_polygon() {
        let verts = vec![[0, 0, 0], [4, 0, 0], [4, 0, 4], [0, 0, 4]];
        let mut polys = vec![vec![0, 1, 2], vec![0, 2, 3]];
        merge_polys(&mut polys, &verts, 6);
        assert_eq!(polys.len(), 1);
        assert_eq!(polys[0].len(), 4);
        assert!(convex(&polys[0], &verts));
    }

    #[test]
    fn a_merge_that_would_be_concave_is_refused() {
        // An L made of two triangles and a square; the concave corner stays a seam.
        let verts = vec![
            [0, 0, 0],
            [6, 0, 0],
            [6, 0, 2],
            [2, 0, 2],
            [2, 0, 6],
            [0, 0, 6],
        ];
        let pts: Vec<P2> = verts.iter().map(|v| (v[0] as i64, v[2] as i64)).collect();
        let mut polys: Vec<Vec<u32>> = triangulate(&pts)
            .into_iter()
            .map(|t| t.iter().map(|&i| i as u32).collect())
            .collect();
        merge_polys(&mut polys, &verts, 6);
        assert_eq!(polys.len(), 2);
        assert!(polys.iter().all(|p| convex(p, &verts)));
    }
}
