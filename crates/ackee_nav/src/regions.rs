//! Watershed regions: the open spans grouped into areas that can each be outlined by one
//! contour.
//!
//! The distance field is flooded from its highest values down, two steps at a time. At each
//! level the regions that exist grow into the spans that have just surfaced, and spans no region
//! reached seed new ones. What comes out is a few round regions per open floor rather than
//! strips, which is what makes the polygons built from them well shaped.
//!
//! One rule here is not in Recast: **no region may cover a column twice.** A ramp that wraps over
//! itself or a spiral stair would otherwise be one region whose outline crosses itself in plan,
//! and no triangulation survives that. Growth and floods refuse a span whose column already holds
//! the region, and merges refuse two regions that share a column.

use std::collections::BTreeSet;

use crate::compact::CompactHeightfield;
use crate::config::AREA_NULL;

/// Set on the regions that fill the tile's border, which are thrown away later.
pub const BORDER_REG: u16 = 0x8000;

/// The region of every open span (0 for none), and one past the largest id.
#[derive(Debug, Clone)]
pub struct Regions {
    /// One per span.
    pub ids: Vec<u16>,
    /// Region ids are below this.
    pub count: u16,
}

fn column_has(chf: &CompactHeightfield, regs: &[u16], i: usize, r: u16) -> bool {
    let (x, z) = chf.coords(i);
    chf.column(x, z).any(|j| j != i && regs[j] == r)
}

/// Grows the watershed regions over `chf`, then drops islands smaller than `min_area` cells that
/// do not touch the border and merges regions smaller than `merge_area` into a neighbour.
pub fn build_regions(chf: &CompactHeightfield, min_area: u32, merge_area: u32) -> Regions {
    let n = chf.spans.len();
    let mut regs = vec![0u16; n];
    let mut rdist = vec![0u16; n];
    let mut next_id: u16 = 1;

    // The border: one region per side, so a tile corner is where the neighbour changes.
    let b = chf.border;
    if b > 0 {
        let w = chf.width;
        let d = chf.depth;
        let sides = [
            (0, b, 0, d),
            (w - b, w, 0, d),
            (0, w, 0, b),
            (0, w, d - b, d),
        ];
        for (x0, x1, z0, z1) in sides {
            let id = next_id | BORDER_REG;
            next_id += 1;
            for z in z0..z1 {
                for x in x0..x1 {
                    for i in chf.column(x, z) {
                        if chf.areas[i] != AREA_NULL {
                            regs[i] = id;
                        }
                    }
                }
            }
        }
    }

    let mut level = (chf.max_dist + 1) & !1;
    while level > 0 {
        level = level.saturating_sub(2);
        expand(chf, &mut regs, &mut rdist, level, Some(8));
        for i in 0..n {
            if chf.dist[i] >= level && regs[i] == 0 && chf.areas[i] != AREA_NULL {
                if next_id >= BORDER_REG - 1 {
                    break;
                }
                if flood(chf, &mut regs, &mut rdist, i, level, next_id) {
                    next_id += 1;
                }
            }
        }
    }
    expand(chf, &mut regs, &mut rdist, 0, None);
    // What growth could not reach without covering a column twice seeds regions of its own.
    for i in 0..n {
        if regs[i] == 0 && chf.areas[i] != AREA_NULL && next_id < BORDER_REG - 1 {
            if flood(chf, &mut regs, &mut rdist, i, 0, next_id) {
                next_id += 1;
            }
            if regs[i] == 0 {
                regs[i] = next_id;
                next_id += 1;
            }
        }
    }

    filter_small(chf, &mut regs, next_id, min_area);
    merge_small(chf, &mut regs, next_id, merge_area);

    // Renumber the survivors 1.. in order of their old ids.
    let mut remap = vec![0u16; next_id as usize + 1];
    let mut count: u16 = 1;
    let mut used = vec![false; next_id as usize + 1];
    for &r in &regs {
        if r != 0 && r & BORDER_REG == 0 {
            used[r as usize] = true;
        }
    }
    for (r, &u) in used.iter().enumerate() {
        if u {
            remap[r] = count;
            count += 1;
        }
    }
    for r in regs.iter_mut() {
        if *r != 0 && *r & BORDER_REG == 0 {
            *r = remap[*r as usize];
        }
    }
    Regions { ids: regs, count }
}

/// Grows the existing regions into unassigned spans at or above `level`, a pass at a time, each
/// span taking the neighbouring region that is nearest in growth steps. `None` grows until
/// nothing changes.
fn expand(
    chf: &CompactHeightfield,
    regs: &mut [u16],
    rdist: &mut [u16],
    level: u16,
    max_iter: Option<u32>,
) {
    let mut list: Vec<usize> = (0..regs.len())
        .filter(|&i| regs[i] == 0 && chf.areas[i] != AREA_NULL && chf.dist[i] >= level)
        .collect();
    let mut iter = 0;
    let mut dirty = Vec::new();
    loop {
        dirty.clear();
        for &i in &list {
            let (x, z) = chf.coords(i);
            let mut best = 0u16;
            let mut best_d = u16::MAX;
            for d in 0..4 {
                if let Some((_, _, ai)) = chf.neighbour(x, z, i, d) {
                    if chf.areas[ai] != chf.areas[i] {
                        continue;
                    }
                    let r = regs[ai];
                    if r != 0 && r & BORDER_REG == 0 && rdist[ai].saturating_add(2) < best_d {
                        best = r;
                        best_d = rdist[ai].saturating_add(2);
                    }
                }
            }
            if best != 0 {
                dirty.push((i, best, best_d));
            }
        }
        let mut applied = 0;
        for &(i, r, d) in &dirty {
            if !column_has(chf, regs, i, r) {
                regs[i] = r;
                rdist[i] = d;
                applied += 1;
            }
        }
        if applied == 0 {
            break;
        }
        list.retain(|&i| regs[i] == 0);
        iter += 1;
        if max_iter.is_some_and(|m| iter >= m) {
            break;
        }
    }
}

/// Floods a new region `r` from `start` over spans no lower than two below `level`. Returns
/// whether any span was kept.
fn flood(
    chf: &CompactHeightfield,
    regs: &mut [u16],
    rdist: &mut [u16],
    start: usize,
    level: u16,
    r: u16,
) -> bool {
    let lev = level.saturating_sub(2);
    let area = chf.areas[start];
    regs[start] = r;
    rdist[start] = 0;
    let mut stack = vec![start];
    let mut count = 0;
    while let Some(ci) = stack.pop() {
        let (cx, cz) = chf.coords(ci);
        // A span touching another region (even diagonally) is left to the growth step, so the
        // regions meet along a line rather than interleaving.
        let mut other = false;
        'dirs: for d in 0..4 {
            if let Some((ax, az, ai)) = chf.neighbour(cx, cz, ci, d) {
                if chf.areas[ai] != area {
                    continue;
                }
                let nr = regs[ai];
                if nr & BORDER_REG != 0 {
                    continue;
                }
                if nr != 0 && nr != r {
                    other = true;
                    break 'dirs;
                }
                if let Some((_, _, bi)) = chf.neighbour(ax, az, ai, (d + 1) & 3) {
                    if chf.areas[bi] != area {
                        continue;
                    }
                    let nr2 = regs[bi];
                    if nr2 != 0 && nr2 & BORDER_REG == 0 && nr2 != r {
                        other = true;
                        break 'dirs;
                    }
                }
            }
        }
        if other {
            regs[ci] = 0;
            continue;
        }
        count += 1;
        for d in 0..4 {
            if let Some((_, _, ai)) = chf.neighbour(cx, cz, ci, d)
                && chf.areas[ai] == area
                && chf.dist[ai] >= lev
                && regs[ai] == 0
                && !column_has(chf, regs, ai, r)
            {
                regs[ai] = r;
                rdist[ai] = 0;
                stack.push(ai);
            }
        }
    }
    count > 0
}

#[derive(Debug, Clone, Default)]
struct RegionInfo {
    spans: u32,
    area: u8,
    neighbours: BTreeSet<u16>,
    overlaps: BTreeSet<u16>,
    border: bool,
}

fn region_info(chf: &CompactHeightfield, regs: &[u16], count: u16) -> Vec<RegionInfo> {
    let mut info = vec![RegionInfo::default(); count as usize + 1];
    let mut in_column = Vec::new();
    for z in 0..chf.depth {
        for x in 0..chf.width {
            in_column.clear();
            for i in chf.column(x, z) {
                let r = regs[i];
                if r == 0 || r & BORDER_REG != 0 {
                    continue;
                }
                let ri = &mut info[r as usize];
                ri.spans += 1;
                ri.area = chf.areas[i];
                in_column.push(r);
                for d in 0..4 {
                    if let Some((_, _, ai)) = chf.neighbour(x, z, i, d) {
                        let nr = regs[ai];
                        if nr & BORDER_REG != 0 {
                            info[r as usize].border = true;
                        } else if nr != 0 && nr != r {
                            info[r as usize].neighbours.insert(nr);
                        }
                    }
                }
            }
            for a in 0..in_column.len() {
                for b in 0..in_column.len() {
                    if in_column[a] != in_column[b] {
                        info[in_column[a] as usize].overlaps.insert(in_column[b]);
                    }
                }
            }
        }
    }
    info
}

/// Removes connected groups of regions smaller than `min_area` that do not reach the border.
fn filter_small(chf: &CompactHeightfield, regs: &mut [u16], count: u16, min_area: u32) {
    let info = region_info(chf, regs, count);
    let mut seen = vec![false; info.len()];
    let mut remove = vec![false; info.len()];
    for start in 1..info.len() {
        if seen[start] || info[start].spans == 0 {
            continue;
        }
        let mut group = vec![start as u16];
        let mut stack = vec![start as u16];
        seen[start] = true;
        let mut total = 0u32;
        let mut border = false;
        while let Some(r) = stack.pop() {
            let ri = &info[r as usize];
            total += ri.spans;
            border |= ri.border;
            for &nb in &ri.neighbours {
                if !seen[nb as usize] {
                    seen[nb as usize] = true;
                    group.push(nb);
                    stack.push(nb);
                }
            }
        }
        if total < min_area && !border {
            for r in group {
                remove[r as usize] = true;
            }
        }
    }
    for r in regs.iter_mut() {
        if *r != 0 && *r & BORDER_REG == 0 && remove[*r as usize] {
            *r = 0;
        }
    }
}

/// Merges regions of fewer than `merge_area` cells into their smallest neighbour of the same
/// area that shares no column with them, one merge at a time, smallest id first.
fn merge_small(chf: &CompactHeightfield, regs: &mut [u16], count: u16, merge_area: u32) {
    loop {
        let info = region_info(chf, regs, count);
        let mut merge = None;
        for r in 1..info.len() {
            let ri = &info[r];
            if ri.spans == 0 || ri.spans > merge_area {
                continue;
            }
            let mut best: Option<(u32, u16)> = None;
            for &nb in &ri.neighbours {
                let ni = &info[nb as usize];
                if ni.area != ri.area
                    || ri.overlaps.contains(&nb)
                    || ni.overlaps.contains(&(r as u16))
                {
                    continue;
                }
                if best.is_none_or(|(s, _)| ni.spans < s) {
                    best = Some((ni.spans, nb));
                }
            }
            if let Some((_, target)) = best {
                merge = Some((r as u16, target));
                break;
            }
        }
        let Some((from, to)) = merge else { break };
        for r in regs.iter_mut() {
            if *r == from {
                *r = to;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AREA_WALKABLE;
    use crate::heightfield::Heightfield;
    use glam::Vec3;

    fn chf_of(hf: &Heightfield) -> CompactHeightfield {
        let mut chf = CompactHeightfield::build(hf, 4, 2, 0);
        chf.build_distance_field();
        chf
    }

    fn count_regions(r: &Regions) -> usize {
        let mut set = BTreeSet::new();
        for &id in &r.ids {
            if id != 0 {
                set.insert(id);
            }
        }
        set.len()
    }

    #[test]
    fn an_open_plaza_is_one_region() {
        let mut hf = Heightfield::new(20, 20, Vec3::ZERO, Vec3::new(20.0, 10.0, 20.0), 1.0, 0.5);
        for z in 0..20 {
            for x in 0..20 {
                hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
            }
        }
        let regions = build_regions(&chf_of(&hf), 8, 400);
        assert_eq!(count_regions(&regions), 1);
        assert!(regions.ids.iter().all(|&r| r == 1));
    }

    #[test]
    fn two_rooms_joined_by_a_corridor_stay_connected_regions() {
        let mut hf = Heightfield::new(30, 12, Vec3::ZERO, Vec3::new(30.0, 10.0, 12.0), 1.0, 0.5);
        for z in 0..12 {
            for x in 0..30 {
                let room = !(12..18).contains(&x);
                let corridor = (5..7).contains(&z);
                if room || corridor {
                    hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
                }
            }
        }
        let regions = build_regions(&chf_of(&hf), 8, 0);
        assert!(count_regions(&regions) >= 2);
        assert!(regions.ids.iter().all(|&r| r != 0));
    }

    #[test]
    fn a_region_never_covers_a_column_twice() {
        // A floor and a balcony straight above it joined by a ramp: the flood would climb the
        // ramp and come back over its own floor.
        let n = 16;
        let mut hf = Heightfield::new(
            n,
            n,
            Vec3::ZERO,
            Vec3::new(n as f32, 40.0, n as f32),
            1.0,
            0.5,
        );
        for z in 0..n {
            for x in 0..n {
                hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
                if x >= 8 {
                    // A balcony over the right half, eight metres up.
                    hf.add_span(x, z, 30, 32, AREA_WALKABLE, 1);
                }
            }
        }
        // A ramp along z = 0..3 rising from the floor at x = 0 to the balcony at x = 7.
        for z in 0..3 {
            for x in 0..8 {
                hf.add_span(x, z, 2, 2 + x as u32 * 4 + 2, AREA_WALKABLE, 1);
            }
        }
        let mut chf = CompactHeightfield::build(&hf, 4, 4, 0);
        chf.build_distance_field();
        let regions = build_regions(&chf, 0, 10_000);
        for z in 0..n {
            for x in 0..n {
                let ids: Vec<u16> = chf
                    .column(x, z)
                    .map(|i| regions.ids[i])
                    .filter(|&r| r != 0)
                    .collect();
                let unique: BTreeSet<u16> = ids.iter().copied().collect();
                assert_eq!(unique.len(), ids.len(), "column ({x}, {z}) holds {ids:?}");
            }
        }
    }

    #[test]
    fn a_small_island_is_dropped_and_the_border_keeps_what_touches_it() {
        let mut hf = Heightfield::new(24, 24, Vec3::ZERO, Vec3::new(24.0, 10.0, 24.0), 1.0, 0.5);
        for z in 0..24 {
            for x in 0..24 {
                let big = x < 10;
                let island = (15..17).contains(&x) && (15..17).contains(&z);
                if big || island {
                    hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
                }
            }
        }
        let regions = build_regions(&chf_of(&hf), 8, 0);
        let island = |x: i32, z: i32| {
            let chf = chf_of(&hf);
            regions.ids[chf.column(x, z).start]
        };
        assert_eq!(island(15, 15), 0);
        assert_ne!(island(2, 2), 0);
    }

    #[test]
    fn regions_are_the_same_every_time() {
        let mut hf = Heightfield::new(20, 20, Vec3::ZERO, Vec3::new(20.0, 10.0, 20.0), 1.0, 0.5);
        for z in 0..20 {
            for x in 0..20 {
                if !(8..12).contains(&x) || z > 15 {
                    hf.add_span(x, z, 0, 2, AREA_WALKABLE, 1);
                }
            }
        }
        let a = build_regions(&chf_of(&hf), 8, 20);
        let b = build_regions(&chf_of(&hf), 8, 20);
        assert_eq!(a.ids, b.ids);
    }
}
