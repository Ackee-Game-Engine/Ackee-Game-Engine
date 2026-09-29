//! Contours: the outline of every region, traced along the voxel edges and simplified.
//!
//! The trace walks each boundary keeping the region on its right, so an outline comes out
//! clockwise in the x–z plane (x right, z up) and the outline of a hole counter-clockwise. Every
//! corner remembers the region across the edge that starts there. Simplifying keeps the corners
//! where that neighbour changes — so two regions agree on where their shared edge ends — and
//! straightens everything between: walls and area borders to within an error, portals between
//! regions not at all, so both sides of a portal end up with the same two points. Walls are then
//! split to a maximum length. Holes are bridged into the outline they sit in.

use crate::compact::CompactHeightfield;
use crate::regions::{BORDER_REG, Regions};

/// Set on a vertex's neighbour when the edge borders a different area.
pub const AREA_BORDER: i32 = 0x1_0000;
const REGION_MASK: i32 = 0xffff;

/// One corner of a contour: grid x, floor height in cells, grid z, and the neighbour across the
/// edge that starts here (a region id, [`BORDER_REG`] set for the tile border, 0 for a wall,
/// [`AREA_BORDER`] set for another area).
pub type ContourVertex = [i32; 4];

/// A region's outline, holes already bridged in.
#[derive(Debug, Clone)]
pub struct Contour {
    /// Simplified corners, clockwise in x–z.
    pub verts: Vec<ContourVertex>,
    /// The region.
    pub region: u16,
    /// Its area.
    pub area: u8,
}

/// Twice the signed area of a polygon in x–z; negative when clockwise (x right, z up).
pub fn signed_area2(verts: &[ContourVertex]) -> i64 {
    let n = verts.len();
    let mut a = 0i64;
    for i in 0..n {
        let p = verts[i];
        let q = verts[(i + 1) % n];
        a += p[0] as i64 * q[2] as i64 - q[0] as i64 * p[2] as i64;
    }
    a
}

/// Traces and simplifies the outline of every region.
pub fn build_contours(
    chf: &CompactHeightfield,
    regions: &Regions,
    max_error: f32,
    max_edge_len: i32,
) -> Vec<Contour> {
    let regs = &regions.ids;
    let n = chf.spans.len();
    // Bit d set: the edge in direction d is a boundary of the span's region.
    let mut flags = vec![0u8; n];
    for z in 0..chf.depth {
        for x in 0..chf.width {
            for i in chf.column(x, z) {
                let r = regs[i];
                if r == 0 || r & BORDER_REG != 0 {
                    continue;
                }
                let mut f = 0u8;
                for d in 0..4 {
                    let same = chf
                        .neighbour(x, z, i, d)
                        .is_some_and(|(_, _, ai)| regs[ai] == r);
                    if !same {
                        f |= 1 << d;
                    }
                }
                flags[i] = f;
            }
        }
    }

    let mut per_region: Vec<Vec<Vec<ContourVertex>>> = vec![Vec::new(); regions.count as usize];
    let mut area_of = vec![0u8; regions.count as usize];
    for z in 0..chf.depth {
        for x in 0..chf.width {
            for i in chf.column(x, z) {
                while flags[i] != 0 {
                    let start_dir = flags[i].trailing_zeros() as usize;
                    let raw = walk(chf, regs, &mut flags, x, z, i, start_dir);
                    let simplified = simplify(&raw, max_error, max_edge_len);
                    if simplified.len() >= 3 {
                        let r = regs[i] as usize;
                        area_of[r] = chf.areas[i];
                        per_region[r].push(simplified);
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    for (r, loops) in per_region.into_iter().enumerate() {
        if loops.is_empty() {
            continue;
        }
        let mut outers = Vec::new();
        let mut holes = Vec::new();
        for l in loops {
            let a = signed_area2(&l);
            if a < 0 {
                outers.push(l);
            } else if a > 0 {
                holes.push(l);
            }
        }
        // Largest outlines first, so a hole goes to the outline that contains it.
        holes.sort_by_key(|h| {
            let (i, _) = leftmost(h);
            (h[i][0], h[i][2])
        });
        let mut assigned: Vec<Vec<Vec<ContourVertex>>> = vec![Vec::new(); outers.len()];
        for h in holes {
            let (li, _) = leftmost(&h);
            let p = h[li];
            if let Some(o) = outers.iter().position(|o| point_in_poly(o, p[0], p[2])) {
                assigned[o].push(h);
            }
        }
        for (mut outer, holes) in outers.into_iter().zip(assigned) {
            for hole in holes.iter() {
                if let Some(merged) = bridge(&outer, hole, &holes) {
                    outer = merged;
                }
            }
            out.push(Contour {
                verts: outer,
                region: r as u16,
                area: area_of[r],
            });
        }
    }
    out
}

/// The start corner of the edge in direction `d` of cell `(x, z)`, walking clockwise.
fn corner(x: i32, z: i32, d: usize) -> (i32, i32) {
    match d {
        0 => (x, z),
        1 => (x, z + 1),
        2 => (x + 1, z + 1),
        _ => (x + 1, z),
    }
}

/// The highest floor among the spans that share the start corner of edge `d`.
fn corner_height(chf: &CompactHeightfield, x: i32, z: i32, i: usize, d: usize) -> i32 {
    let mut h = chf.spans[i].y as i32;
    let d2 = (d + 3) & 3;
    if let Some((ax, az, ai)) = chf.neighbour(x, z, i, d) {
        h = h.max(chf.spans[ai].y as i32);
        if let Some((_, _, bi)) = chf.neighbour(ax, az, ai, d2) {
            h = h.max(chf.spans[bi].y as i32);
        }
    }
    if let Some((ax, az, ai)) = chf.neighbour(x, z, i, d2) {
        h = h.max(chf.spans[ai].y as i32);
        if let Some((_, _, bi)) = chf.neighbour(ax, az, ai, d) {
            h = h.max(chf.spans[bi].y as i32);
        }
    }
    h
}

fn walk(
    chf: &CompactHeightfield,
    regs: &[u16],
    flags: &mut [u8],
    mut x: i32,
    mut z: i32,
    mut i: usize,
    mut d: usize,
) -> Vec<ContourVertex> {
    let (start_i, start_d) = (i, d);
    let mut out = Vec::new();
    for _ in 0..100_000 {
        if flags[i] & (1 << d) != 0 {
            let (px, pz) = corner(x, z, d);
            let py = corner_height(chf, x, z, i, d);
            let nr = match chf.neighbour(x, z, i, d) {
                Some((_, _, ai)) => {
                    let mut r = regs[ai] as i32;
                    if chf.areas[ai] != chf.areas[i] {
                        r |= AREA_BORDER;
                    }
                    r
                }
                None => 0,
            };
            out.push([px, py, pz, nr]);
            flags[i] &= !(1 << d);
            d = (d + 1) & 3;
        } else {
            let (nx, nz, ni) = chf
                .neighbour(x, z, i, d)
                .expect("an edge that is not a boundary has a neighbour in the region");
            x = nx;
            z = nz;
            i = ni;
            d = (d + 3) & 3;
        }
        if i == start_i && d == start_d {
            break;
        }
    }
    out
}

fn is_wall_or_area_edge(nr: i32) -> bool {
    nr & REGION_MASK == 0 || nr & AREA_BORDER != 0
}

/// Squared distance from `(px, pz)` to the segment `a`–`b`, in cells.
fn dist_pt_seg2(px: i32, pz: i32, ax: i32, az: i32, bx: i32, bz: i32) -> f32 {
    let (px, pz, ax, az, bx, bz) = (
        px as f32, pz as f32, ax as f32, az as f32, bx as f32, bz as f32,
    );
    let dx = bx - ax;
    let dz = bz - az;
    let len2 = dx * dx + dz * dz;
    let mut t = if len2 > 0.0 {
        ((px - ax) * dx + (pz - az) * dz) / len2
    } else {
        0.0
    };
    t = t.clamp(0.0, 1.0);
    let ex = ax + t * dx - px;
    let ez = az + t * dz - pz;
    ex * ex + ez * ez
}

/// Keeps the corners where the neighbour changes, then refines walls and area borders to
/// `max_error` cells and splits walls longer than `max_edge_len` cells (0 for no limit).
fn simplify(raw: &[ContourVertex], max_error: f32, max_edge_len: i32) -> Vec<ContourVertex> {
    let n = raw.len();
    if n < 3 {
        return Vec::new();
    }
    // Indices into `raw` of the kept corners, in order.
    let mut kept: Vec<usize> = (0..n)
        .filter(|&k| raw[k][3] != raw[(k + n - 1) % n][3])
        .collect();
    if kept.is_empty() {
        // One neighbour all round: keep the lower-left and upper-right corners.
        let mut ll = 0;
        let mut ur = 0;
        for k in 0..n {
            let (x, z) = (raw[k][0], raw[k][2]);
            if (x, z) < (raw[ll][0], raw[ll][2]) {
                ll = k;
            }
            if (x, z) > (raw[ur][0], raw[ur][2]) {
                ur = k;
            }
        }
        kept.push(ll);
        if ur != ll {
            kept.push(ur);
        }
        kept.sort_unstable();
    }

    // Refine: add the farthest raw point between two kept corners until everything is close.
    let max_err2 = max_error * max_error;
    let mut k = 0;
    while k < kept.len() {
        let ia = kept[k];
        let ib = kept[(k + 1) % kept.len()];
        let a = raw[ia];
        let b = raw[ib];
        let mut best: Option<usize> = None;
        if is_wall_or_area_edge(raw[ia][3]) {
            // Walk the raw points between in a fixed direction (from the lexicographically
            // smaller end), so an edge shared by two regions refines the same way from both.
            let between = (ib + n - ia) % n;
            let between = if between == 0 { n } else { between };
            let forward = (a[0], a[2]) < (b[0], b[2]);
            let mut max_d = max_err2;
            for s in 1..between {
                let idx = if forward {
                    (ia + s) % n
                } else {
                    (ib + n - s) % n
                };
                let (sx, sz, ex, ez) = if forward {
                    (a[0], a[2], b[0], b[2])
                } else {
                    (b[0], b[2], a[0], a[2])
                };
                let d = dist_pt_seg2(raw[idx][0], raw[idx][2], sx, sz, ex, ez);
                if d > max_d {
                    max_d = d;
                    best = Some(idx);
                }
            }
        }
        match best {
            Some(idx) => kept.insert(k + 1, idx),
            None => k += 1,
        }
    }

    // Split long walls.
    if max_edge_len > 0 {
        let max2 = (max_edge_len * max_edge_len) as i64;
        let mut k = 0;
        while k < kept.len() {
            let ia = kept[k];
            let ib = kept[(k + 1) % kept.len()];
            let a = raw[ia];
            let b = raw[ib];
            let dx = (b[0] - a[0]) as i64;
            let dz = (b[2] - a[2]) as i64;
            let between = {
                let t = (ib + n - ia) % n;
                if t == 0 { n } else { t }
            };
            if raw[ia][3] & REGION_MASK == 0 && dx * dx + dz * dz > max2 && between > 1 {
                let idx = (ia + between / 2) % n;
                kept.insert(k + 1, idx);
            } else {
                k += 1;
            }
        }
    }

    let mut out: Vec<ContourVertex> = kept.iter().map(|&k| raw[k]).collect();
    // Drop repeated points.
    let mut i = 0;
    while out.len() > 1 && i < out.len() {
        let j = (i + 1) % out.len();
        if out[i][0] == out[j][0] && out[i][2] == out[j][2] {
            out.remove(j);
        } else {
            i += 1;
        }
    }
    out
}

fn leftmost(v: &[ContourVertex]) -> (usize, ContourVertex) {
    let mut best = 0;
    for i in 1..v.len() {
        if (v[i][0], v[i][2]) < (v[best][0], v[best][2]) {
            best = i;
        }
    }
    (best, v[best])
}

/// Even–odd point in polygon, with the point nudged by half a cell so it never lies on an edge.
fn point_in_poly(poly: &[ContourVertex], x: i32, z: i32) -> bool {
    let px = x as f64 + 0.25;
    let pz = z as f64 + 0.25;
    let n = poly.len();
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, zi) = (poly[i][0] as f64, poly[i][2] as f64);
        let (xj, zj) = (poly[j][0] as f64, poly[j][2] as f64);
        if (zi > pz) != (zj > pz) && px < (xj - xi) * (pz - zi) / (zj - zi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn orient(a: (i64, i64), b: (i64, i64), c: (i64, i64)) -> i64 {
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

fn on_segment(a: (i64, i64), b: (i64, i64), p: (i64, i64)) -> bool {
    p.0 >= a.0.min(b.0) && p.0 <= a.0.max(b.0) && p.1 >= a.1.min(b.1) && p.1 <= a.1.max(b.1)
}

/// Whether segments `a`–`b` and `c`–`d` touch anywhere, endpoints shared by position excluded.
fn segments_touch(a: (i64, i64), b: (i64, i64), c: (i64, i64), d: (i64, i64)) -> bool {
    if a == c || a == d || b == c || b == d {
        return false;
    }
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    if ((o1 > 0 && o2 < 0) || (o1 < 0 && o2 > 0)) && ((o3 > 0 && o4 < 0) || (o3 < 0 && o4 > 0)) {
        return true;
    }
    (o1 == 0 && on_segment(a, b, c))
        || (o2 == 0 && on_segment(a, b, d))
        || (o3 == 0 && on_segment(c, d, a))
        || (o4 == 0 && on_segment(c, d, b))
}

/// Joins `hole` into `outer` with the shortest bridge that crosses no edge of either or of the
/// other holes, and whose middle lies inside the outline and outside the hole.
fn bridge(
    outer: &[ContourVertex],
    hole: &[ContourVertex],
    all_holes: &[Vec<ContourVertex>],
) -> Option<Vec<ContourVertex>> {
    let xz = |v: &ContourVertex| (v[0] as i64, v[2] as i64);
    let mut order: Vec<usize> = (0..hole.len()).collect();
    order.sort_by_key(|&i| (hole[i][0], hole[i][2], i));
    for &hi in order.iter().take(8) {
        let hp = xz(&hole[hi]);
        let mut best: Option<(i64, usize)> = None;
        for (oi, ov) in outer.iter().enumerate() {
            let op = xz(ov);
            let d = (op.0 - hp.0).pow(2) + (op.1 - hp.1).pow(2);
            if best.is_some_and(|(bd, _)| d >= bd) {
                continue;
            }
            let crosses = |poly: &[ContourVertex]| {
                (0..poly.len()).any(|k| {
                    let c = xz(&poly[k]);
                    let e = xz(&poly[(k + 1) % poly.len()]);
                    segments_touch(hp, op, c, e)
                })
            };
            if crosses(outer) || all_holes.iter().any(|h| crosses(h)) {
                continue;
            }
            // The bridge's midpoint must be in the outline and outside every hole.
            let mx = (hp.0 + op.0) as f64 * 0.5;
            let mz = (hp.1 + op.1) as f64 * 0.5;
            let inside = |poly: &[ContourVertex]| {
                let n = poly.len();
                let mut inside = false;
                let mut j = n - 1;
                for i in 0..n {
                    let (xi, zi) = (poly[i][0] as f64, poly[i][2] as f64);
                    let (xj, zj) = (poly[j][0] as f64, poly[j][2] as f64);
                    if (zi > mz) != (zj > mz) && mx < (xj - xi) * (mz - zi) / (zj - zi) + xi {
                        inside = !inside;
                    }
                    j = i;
                }
                inside
            };
            if !inside(outer) || all_holes.iter().any(|h| inside(h)) {
                continue;
            }
            best = Some((d, oi));
        }
        if let Some((_, oi)) = best {
            let mut merged = Vec::with_capacity(outer.len() + hole.len() + 2);
            merged.extend_from_slice(&outer[..=oi]);
            for k in 0..=hole.len() {
                merged.push(hole[(hi + k) % hole.len()]);
            }
            merged.extend_from_slice(&outer[oi..]);
            return Some(merged);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AREA_WALKABLE;
    use crate::heightfield::Heightfield;
    use crate::regions::build_regions;
    use glam::Vec3;

    fn contours_of(hf: &Heightfield, merge: u32) -> Vec<Contour> {
        let mut chf = CompactHeightfield::build(hf, 4, 2, 0);
        chf.build_distance_field();
        let regions = build_regions(&chf, 0, merge);
        build_contours(&chf, &regions, 1.3, 0)
    }

    #[test]
    fn a_square_floor_has_a_square_clockwise_outline() {
        let mut hf = Heightfield::new(8, 8, Vec3::ZERO, Vec3::new(8.0, 10.0, 8.0), 1.0, 0.5);
        for z in 0..8 {
            for x in 0..8 {
                hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
            }
        }
        let c = contours_of(&hf, 1000);
        assert_eq!(c.len(), 1);
        let mut corners: Vec<(i32, i32)> = c[0].verts.iter().map(|v| (v[0], v[2])).collect();
        assert!(signed_area2(&c[0].verts) < 0);
        corners.sort();
        assert_eq!(corners, vec![(0, 0), (0, 8), (8, 0), (8, 8)]);
        assert!(c[0].verts.iter().all(|v| v[1] == 2));
    }

    #[test]
    fn two_regions_agree_on_their_shared_edge() {
        // Two areas side by side: the shared edge is an area border on both sides.
        let mut hf = Heightfield::new(12, 6, Vec3::ZERO, Vec3::new(12.0, 10.0, 6.0), 1.0, 0.5);
        for z in 0..6 {
            for x in 0..12 {
                hf.add_span(x, z, 0, 2, if x < 6 { AREA_WALKABLE } else { 4 }, 1);
            }
        }
        let c = contours_of(&hf, 0);
        assert_eq!(c.len(), 2);
        let on_seam = |c: &Contour| {
            let mut v: Vec<(i32, i32)> = c
                .verts
                .iter()
                .filter(|v| v[0] == 6)
                .map(|v| (v[0], v[2]))
                .collect();
            v.sort();
            v
        };
        assert_eq!(on_seam(&c[0]), on_seam(&c[1]));
        assert_eq!(on_seam(&c[0]), vec![(6, 0), (6, 6)]);
    }

    #[test]
    fn a_hole_is_bridged_into_its_outline() {
        let mut hf = Heightfield::new(12, 12, Vec3::ZERO, Vec3::new(12.0, 10.0, 12.0), 1.0, 0.5);
        for z in 0..12 {
            for x in 0..12 {
                if !((5..7).contains(&x) && (5..7).contains(&z)) {
                    hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
                }
            }
        }
        let c = contours_of(&hf, 10_000);
        // However the watershed cut it, every corner of the pillar is in some outline.
        for p in [(5, 5), (7, 5), (7, 7), (5, 7)] {
            assert!(
                c.iter().any(|c| c.verts.iter().any(|v| (v[0], v[2]) == p)),
                "{p:?} missing"
            );
        }
    }
}
