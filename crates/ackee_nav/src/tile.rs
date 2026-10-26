//! One tile of a walking agent's mesh: the whole pipeline, from the triangles that touch the
//! tile to its polygons, their detail and the ledges generated links may start from.

use glam::Vec3;

use crate::compact::CompactHeightfield;
use crate::config::{
    AREA_NULL, AgentType, BakeSettings, MAX_VERTS_PER_POLY, NavInput, det_cos_degrees,
};
use crate::contours::build_contours;
use crate::detail::{Detail, HeightSampler, build_detail};
use crate::heightfield::Heightfield;
use crate::polymesh::{NO_NEIGHBOUR, PORTAL, build_poly_mesh};
use crate::regions::build_regions;

/// A polygon of a baked tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TilePoly {
    /// Indices into the tile's vertices, counter-clockwise; the first `count` are used.
    pub verts: [u16; MAX_VERTS_PER_POLY],
    /// Per edge: 0 for none, a polygon index plus one inside the tile, or `PORTAL | side`.
    pub neis: [u16; MAX_VERTS_PER_POLY],
    /// How many vertices.
    pub count: u8,
    /// The area.
    pub area: u8,
}

impl TilePoly {
    /// Whether edge `e` is a portal to a neighbouring tile, and on which side.
    pub fn portal_side(&self, e: usize) -> Option<u16> {
        let n = self.neis[e];
        (n & PORTAL != 0).then_some(n & 0x3)
    }

    /// The neighbour inside the tile across edge `e`.
    pub fn internal_neighbour(&self, e: usize) -> Option<usize> {
        let n = self.neis[e];
        (n != NO_NEIGHBOUR && n & PORTAL == 0).then(|| n as usize - 1)
    }
}

/// A point on a ledge from which a generated link may leave, and which way is off it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ledge {
    /// On the ledge's edge, at floor height.
    pub point: Vec3,
    /// Outward, horizontal, unit length.
    pub outward: Vec3,
}

/// A baked tile.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavTile {
    /// The tile's column.
    pub tx: i32,
    /// The tile's row.
    pub tz: i32,
    /// World-space vertices.
    pub verts: Vec<Vec3>,
    /// Polygons.
    pub polys: Vec<TilePoly>,
    /// One per polygon.
    pub details: Vec<Detail>,
    /// Where generated links may start.
    pub ledges: Vec<Ledge>,
}

impl NavTile {
    /// A polygon's corners in world space.
    pub fn poly_verts(&self, p: usize) -> impl Iterator<Item = Vec3> + '_ {
        let poly = &self.polys[p];
        poly.verts[..poly.count as usize]
            .iter()
            .map(|&v| self.verts[v as usize])
    }

    /// The world-space bounds of a polygon, including its detail heights.
    pub fn poly_bounds(&self, p: usize) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in self.poly_verts(p) {
            min = min.min(v);
            max = max.max(v);
        }
        if let Some(d) = self.details.get(p) {
            for &v in &d.verts {
                min.y = min.y.min(v.y);
                max.y = max.y.max(v.y);
            }
        }
        (min, max)
    }
}

/// The agent's sizes in cells.
#[derive(Debug, Clone, Copy)]
pub struct AgentCells {
    /// Clearance.
    pub height: i32,
    /// Step.
    pub climb: i32,
    /// Radius.
    pub radius: i32,
    /// Border around a tile.
    pub border: i32,
}

impl AgentCells {
    /// `agent` measured in `settings`' cells.
    pub fn of(agent: &AgentType, settings: &BakeSettings) -> Self {
        let height = (agent.height / settings.cell_height).ceil().max(1.0) as i32;
        let climb = (agent.step_height / settings.cell_height).floor().max(0.0) as i32;
        let radius = (agent.radius / settings.cell_size).ceil().max(0.0) as i32;
        Self {
            height,
            climb,
            radius,
            border: radius + 3,
        }
    }
}

/// How many tiles cover the bounds, along x and z.
pub fn tile_counts(settings: &BakeSettings) -> (i32, i32) {
    let size = settings.tile_size.max(1) as f32 * settings.cell_size;
    let ext = settings.bounds_max - settings.bounds_min;
    (
        ((ext.x / size).ceil() as i32).max(1),
        ((ext.z / size).ceil() as i32).max(1),
    )
}

/// The world x of a global cell column (and z likewise): computed one way everywhere, so two
/// tiles agree to the bit on the line between them.
#[inline]
pub fn cell_to_world(origin: f32, cell: i32, cs: f32) -> f32 {
    origin + cell as f32 * cs
}

/// The triangles touching each tile (with `margin` cells around it), in input order.
pub fn tile_triangles(input: &NavInput, settings: &BakeSettings, margin: i32) -> Vec<Vec<u32>> {
    tile_triangles_where(input, settings, margin, |_| true)
}

/// The same, listing only the tiles `wanted` says yes to (the rest are left empty): a rebake's.
pub fn tile_triangles_where(
    input: &NavInput,
    settings: &BakeSettings,
    margin: i32,
    wanted: impl Fn(usize) -> bool,
) -> Vec<Vec<u32>> {
    let (tw, td) = tile_counts(settings);
    let mut lists = vec![Vec::new(); (tw * td) as usize];
    let cs = settings.cell_size;
    let ts = settings.tile_size.max(1) as i32;
    for (t, tri) in input.triangles.iter().enumerate() {
        let v = [
            input.vertices[tri[0] as usize],
            input.vertices[tri[1] as usize],
            input.vertices[tri[2] as usize],
        ];
        let min = v[0].min(v[1]).min(v[2]);
        let max = v[0].max(v[1]).max(v[2]);
        if max.y < settings.bounds_min.y || min.y > settings.bounds_max.y {
            continue;
        }
        let cx0 = ((min.x - settings.bounds_min.x) / cs).floor() as i32 - margin;
        let cx1 = ((max.x - settings.bounds_min.x) / cs).floor() as i32 + margin;
        let cz0 = ((min.z - settings.bounds_min.z) / cs).floor() as i32 - margin;
        let cz1 = ((max.z - settings.bounds_min.z) / cs).floor() as i32 + margin;
        let tx0 = cx0.div_euclid(ts).max(0);
        let tx1 = cx1.div_euclid(ts).min(tw - 1);
        let tz0 = cz0.div_euclid(ts).max(0);
        let tz1 = cz1.div_euclid(ts).min(td - 1);
        for tz in tz0..=tz1 {
            for tx in tx0..=tx1 {
                let tile = (tx + tz * tw) as usize;
                if wanted(tile) {
                    lists[tile].push(t as u32);
                }
            }
        }
    }
    lists
}

/// Bakes one tile for one agent from the triangles listed for it.
pub fn bake_tile(
    input: &NavInput,
    triangles: &[u32],
    agent: &AgentType,
    settings: &BakeSettings,
    tx: i32,
    tz: i32,
) -> NavTile {
    let hf = rasterize_tile(input, triangles, agent, settings, tx, tz);
    finish_tile(hf, input, triangles, agent, settings, tx, tz)
}

/// The box a tile's heightfield covers for an agent (its border included) and how many
/// columns it has a side.
pub fn tile_bounds(
    agent: &AgentType,
    settings: &BakeSettings,
    tx: i32,
    tz: i32,
) -> (Vec3, Vec3, i32) {
    let cells = AgentCells::of(agent, settings);
    let cs = settings.cell_size;
    let ts = settings.tile_size.max(1) as i32;
    let border = cells.border;
    let gx0 = tx * ts;
    let gz0 = tz * ts;
    let width = ts + 2 * border;
    let bmin = Vec3::new(
        cell_to_world(settings.bounds_min.x, gx0 - border, cs),
        settings.bounds_min.y,
        cell_to_world(settings.bounds_min.z, gz0 - border, cs),
    );
    let bmax = Vec3::new(
        cell_to_world(settings.bounds_min.x, gx0 + ts + border, cs),
        settings.bounds_max.y,
        cell_to_world(settings.bounds_min.z, gz0 + ts + border, cs),
    );
    (bmin, bmax, width)
}

/// A triangle's area for an agent: its own, or none where it is steeper than the agent climbs.
pub fn triangle_area(input: &NavInput, t: u32, walkable_cos: f32) -> u8 {
    let tri = input.triangles[t as usize];
    let v = [
        input.vertices[tri[0] as usize],
        input.vertices[tri[1] as usize],
        input.vertices[tri[2] as usize],
    ];
    let n = (v[1] - v[0]).cross(v[2] - v[0]);
    let len = n.length();
    let mut area = input.areas.get(t as usize).copied().unwrap_or(AREA_NULL);
    if len <= 0.0 || n.y.abs() < walkable_cos * len {
        area = AREA_NULL;
    }
    area
}

/// The first stage of a tile's bake: its triangles rasterized into an empty heightfield, the
/// spans of each column merged. The GPU does this stage too (`crate::gpu`), to the same
/// spans.
pub fn rasterize_tile(
    input: &NavInput,
    triangles: &[u32],
    agent: &AgentType,
    settings: &BakeSettings,
    tx: i32,
    tz: i32,
) -> Heightfield {
    let cells = AgentCells::of(agent, settings);
    let (bmin, bmax, width) = tile_bounds(agent, settings, tx, tz);
    let mut hf = Heightfield::new(
        width,
        width,
        bmin,
        bmax,
        settings.cell_size,
        settings.cell_height,
    );
    let walkable_cos = det_cos_degrees(agent.max_slope);
    for &t in triangles {
        let tri = input.triangles[t as usize];
        let v = [
            input.vertices[tri[0] as usize],
            input.vertices[tri[1] as usize],
            input.vertices[tri[2] as usize],
        ];
        let area = triangle_area(input, t, walkable_cos);
        hf.rasterize_triangle(v, area, cells.climb.max(0) as u32);
    }
    hf
}

/// The rest of a tile's bake, from its rasterized heightfield: the filters, the compact
/// heightfield, regions, contours, polygons, their detail and the ledges.
pub fn finish_tile(
    mut hf: Heightfield,
    input: &NavInput,
    triangles: &[u32],
    agent: &AgentType,
    settings: &BakeSettings,
    tx: i32,
    tz: i32,
) -> NavTile {
    filter_tile(&mut hf, agent, settings);
    finish_filtered_tile(hf, input, triangles, agent, settings, tx, tz)
}

/// The second stage of a tile's bake: the walkable, ledge and low-height filters over its
/// heightfield. The GPU does this stage too (`crate::gpu`), to the same areas.
pub fn filter_tile(hf: &mut Heightfield, agent: &AgentType, settings: &BakeSettings) {
    let cells = AgentCells::of(agent, settings);
    hf.filter(cells.height as u32, cells.climb as u32);
}

/// The rest of a tile's bake from its filtered heightfield: the compact heightfield, regions,
/// contours, polygons, their detail and the ledges. All on the CPU.
pub fn finish_filtered_tile(
    hf: Heightfield,
    input: &NavInput,
    triangles: &[u32],
    agent: &AgentType,
    settings: &BakeSettings,
    tx: i32,
    tz: i32,
) -> NavTile {
    let cells = AgentCells::of(agent, settings);
    let cs = settings.cell_size;
    let ch = settings.cell_height;
    let ts = settings.tile_size.max(1) as i32;
    let border = cells.border;
    let gx0 = tx * ts;
    let gz0 = tz * ts;
    let width = ts + 2 * border;

    let mut chf = CompactHeightfield::build(&hf, cells.height, cells.climb, border);
    chf.erode(cells.radius);
    for volume in &input.volumes {
        chf.mark_volume(volume);
    }
    chf.build_distance_field();
    let regions = build_regions(&chf, settings.min_region_area, settings.merge_region_area);
    let max_edge = if settings.max_edge_len > 0.0 {
        (settings.max_edge_len / cs).floor() as i32
    } else {
        0
    };
    let contours = build_contours(&chf, &regions, settings.max_edge_error, max_edge);
    let pmesh = build_poly_mesh(&contours, border, width, width);

    let verts: Vec<Vec3> = pmesh
        .verts
        .iter()
        .map(|v| {
            Vec3::new(
                cell_to_world(settings.bounds_min.x, gx0 + v[0] - border, cs),
                settings.bounds_min.y + v[1] as f32 * ch,
                cell_to_world(settings.bounds_min.z, gz0 + v[2] - border, cs),
            )
        })
        .collect();
    let mut polys = Vec::with_capacity(pmesh.polys.len());
    for p in &pmesh.polys {
        let mut tp = TilePoly {
            verts: [0; MAX_VERTS_PER_POLY],
            neis: [NO_NEIGHBOUR; MAX_VERTS_PER_POLY],
            count: p.verts.len() as u8,
            area: p.area,
        };
        for (k, &v) in p.verts.iter().enumerate() {
            tp.verts[k] = v as u16;
            tp.neis[k] = p.neis[k];
        }
        polys.push(tp);
    }
    let sampler = HeightSampler::new(&chf);
    let details = polys
        .iter()
        .map(|p| {
            let corners: Vec<Vec3> = p.verts[..p.count as usize]
                .iter()
                .map(|&v| verts[v as usize])
                .collect();
            build_detail(
                &corners,
                &sampler,
                settings.detail_sample_dist,
                settings.detail_max_error,
            )
        })
        .collect();

    let mut tile = NavTile {
        tx,
        tz,
        verts,
        polys,
        details,
        ledges: Vec::new(),
    };
    if agent.drop_height > 0.0 || agent.climb_height > 0.0 {
        tile.ledges = find_ledges(&tile, input, triangles, agent, settings);
    }
    tile
}

/// Points along the tile's outer edges (not portals) where the floor ends in open air rather
/// than a wall, spaced about 1.5 m apart.
fn find_ledges(
    tile: &NavTile,
    input: &NavInput,
    triangles: &[u32],
    agent: &AgentType,
    settings: &BakeSettings,
) -> Vec<Ledge> {
    let mut out = Vec::new();
    let reach = agent.radius * 2.0 + settings.cell_size * 2.0;
    for (p, poly) in tile.polys.iter().enumerate() {
        let n = poly.count as usize;
        let corners: Vec<Vec3> = tile.poly_verts(p).collect();
        for e in 0..n {
            if poly.neis[e] != NO_NEIGHBOUR {
                continue;
            }
            let a = corners[e];
            let b = corners[(e + 1) % n];
            let d = Vec3::new(b.x - a.x, 0.0, b.z - a.z);
            let len = d.length();
            if len < 0.5 {
                continue;
            }
            // Counter-clockwise, so the inside is on the left and outward is on the right.
            let outward = Vec3::new(d.z, 0.0, -d.x) / len;
            let count = ((len / 1.5).floor() as usize).max(1);
            for k in 0..count {
                let t = (k as f32 + 0.5) / count as f32;
                let point = a + (b - a) * t;
                // Open air: a horizontal probe at knee and chest height hits nothing.
                let blocked = [agent.step_height + 0.1, agent.height * 0.6]
                    .iter()
                    .any(|&h| {
                        let from = point + Vec3::Y * h;
                        let to = from + outward * reach;
                        triangles.iter().any(|&t| {
                            let tri = input.triangles[t as usize];
                            segment_hits_triangle(
                                from,
                                to,
                                input.vertices[tri[0] as usize],
                                input.vertices[tri[1] as usize],
                                input.vertices[tri[2] as usize],
                            )
                        })
                    });
                if !blocked {
                    out.push(Ledge { point, outward });
                }
            }
        }
    }
    out
}

/// Whether the segment `p`–`q` crosses the triangle (Möller–Trumbore, both faces).
pub fn segment_hits_triangle(p: Vec3, q: Vec3, a: Vec3, b: Vec3, c: Vec3) -> bool {
    let dir = q - p;
    let e1 = b - a;
    let e2 = c - a;
    let h = dir.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-9 {
        return false;
    }
    let inv = 1.0 / det;
    let s = p - a;
    let u = s.dot(h) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let qv = s.cross(e1);
    let v = dir.dot(qv) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let t = e2.dot(qv) * inv;
    (0.0..=1.0).contains(&t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(min: Vec3, max: Vec3) -> BakeSettings {
        BakeSettings {
            bounds_min: min,
            bounds_max: max,
            tile_size: 64,
            ..BakeSettings::default()
        }
    }

    fn bake_one(input: &NavInput, s: &BakeSettings, agent: &AgentType) -> NavTile {
        let lists = tile_triangles(input, s, 16);
        bake_tile(input, &lists[0], agent, s, 0, 0)
    }

    #[test]
    fn a_floor_bakes_to_convex_polygons_inset_by_the_radius() {
        let mut input = NavInput::default();
        input.add_box(Vec3::new(0.0, -1.0, 0.0), Vec3::new(10.0, 0.0, 10.0));
        let s = settings(Vec3::new(0.0, -2.0, 0.0), Vec3::new(10.0, 5.0, 10.0));
        let tile = bake_one(&input, &s, &AgentType::human("h"));
        assert!(!tile.polys.is_empty());
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &tile.verts {
            min = min.min(*v);
            max = max.max(*v);
        }
        // The box's edge is a ledge; the agent keeps its radius (0.4 m, two cells) from it.
        assert!(min.x >= 0.3 && min.x <= 1.0, "{min}");
        assert!(max.x <= 9.7 && max.x >= 9.0, "{max}");
        assert!(tile.verts.iter().all(|v| v.y.abs() < 0.21));
        for p in 0..tile.polys.len() {
            let c: Vec<Vec3> = tile.poly_verts(p).collect();
            for i in 0..c.len() {
                let (a, b, d) = (c[i], c[(i + 1) % c.len()], c[(i + 2) % c.len()]);
                let cr = (b.x - a.x) * (d.z - a.z) - (b.z - a.z) * (d.x - a.x);
                assert!(cr > 0.0, "polygon {p} is not convex and counter-clockwise");
            }
        }
    }

    #[test]
    fn a_slope_over_the_limit_is_not_floor() {
        let mut input = NavInput::default();
        // A 60-degree ramp and a 30-degree one.
        let steep = 60f32.to_radians().tan();
        let gentle = 30f32.to_radians().tan();
        input.add_mesh(
            &[
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(4.0, 4.0 * steep, 0.0),
                Vec3::new(4.0, 4.0 * steep, 6.0),
                Vec3::new(0.0, 0.0, 6.0),
            ],
            &[[0, 1, 2], [0, 2, 3]],
            crate::config::AREA_WALKABLE,
        );
        input.add_mesh(
            &[
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(16.0, 6.0 * gentle, 0.0),
                Vec3::new(16.0, 6.0 * gentle, 6.0),
                Vec3::new(10.0, 0.0, 6.0),
            ],
            &[[0, 1, 2], [0, 2, 3]],
            crate::config::AREA_WALKABLE,
        );
        let s = settings(Vec3::new(-1.0, -1.0, -1.0), Vec3::new(17.0, 10.0, 7.0));
        let tile = bake_one(&input, &s, &AgentType::human("h"));
        assert!(!tile.polys.is_empty());
        assert!(
            tile.verts.iter().all(|v| v.x > 9.0),
            "only the gentle ramp is walkable"
        );
    }

    #[test]
    fn a_door_lower_than_the_agent_is_closed() {
        let mut input = NavInput::default();
        input.add_box(Vec3::new(0.0, -1.0, 0.0), Vec3::new(12.0, 0.0, 6.0));
        // A wall across x = 6 with a 1.2 m-high gap from z = 2 to 4.
        input.add_box(Vec3::new(5.8, 0.0, 0.0), Vec3::new(6.2, 3.0, 2.0));
        input.add_box(Vec3::new(5.8, 0.0, 4.0), Vec3::new(6.2, 3.0, 6.0));
        input.add_box(Vec3::new(5.8, 1.2, 2.0), Vec3::new(6.2, 3.0, 4.0));
        let s = settings(Vec3::new(0.0, -2.0, 0.0), Vec3::new(12.0, 5.0, 6.0));
        let tall = bake_one(&input, &s, &AgentType::human("h"));
        let mut short = AgentType::human("s");
        short.height = 1.0;
        short.radius = 0.3;
        let low = bake_one(&input, &s, &short);
        let crosses = |t: &NavTile| {
            (0..t.polys.len()).any(|p| {
                let (min, max) = t.poly_bounds(p);
                min.x < 6.0 && max.x > 6.0
            })
        };
        assert!(!crosses(&tall), "the tall agent's floor stops at the door");
        assert!(crosses(&low), "the short agent's floor goes through");
    }

    #[test]
    fn a_roof_over_a_street_is_a_second_floor() {
        let mut input = NavInput::default();
        input.add_box(Vec3::new(0.0, -1.0, 0.0), Vec3::new(16.0, 0.0, 16.0));
        // A slab 4 m up over the middle, on pillars at its corners.
        input.add_box(Vec3::new(4.0, 4.0, 4.0), Vec3::new(12.0, 4.3, 12.0));
        let s = settings(Vec3::new(0.0, -2.0, 0.0), Vec3::new(16.0, 8.0, 16.0));
        let tile = bake_one(&input, &s, &AgentType::human("h"));
        let high = (0..tile.polys.len())
            .filter(|&p| tile.poly_bounds(p).0.y > 4.0)
            .count();
        let low_under = (0..tile.polys.len())
            .filter(|&p| {
                let (min, max) = tile.poly_bounds(p);
                max.y < 0.5 && min.x < 8.0 && max.x > 8.0 && min.z < 8.0 && max.z > 8.0
            })
            .count();
        assert!(high > 0, "the roof is floor");
        assert!(low_under > 0, "and so is the street under it");
    }

    #[test]
    fn a_segment_through_a_wall_hits_it() {
        let a = Vec3::new(0.0, 0.0, 0.0);
        let b = Vec3::new(0.0, 2.0, 0.0);
        let c = Vec3::new(0.0, 0.0, 2.0);
        assert!(segment_hits_triangle(
            Vec3::new(-1.0, 0.5, 0.5),
            Vec3::new(1.0, 0.5, 0.5),
            a,
            b,
            c
        ));
        assert!(!segment_hits_triangle(
            Vec3::new(-1.0, 0.5, 0.5),
            Vec3::new(-0.1, 0.5, 0.5),
            a,
            b,
            c
        ));
    }
}
