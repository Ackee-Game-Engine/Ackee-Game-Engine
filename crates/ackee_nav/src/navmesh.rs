//! A walking agent's navigation mesh: its tiles, stitched together, and its off-mesh links.
//!
//! Polygons are addressed by [`PolyRef`]: a tile index and a polygon index. Off-mesh links are
//! addressed the same way under a reserved tile index, one reference per direction a link can be
//! taken, so a two-way ladder is two one-way connections and a search never has to ask which end
//! it came in by.
//!
//! Adjacency is not stored in the baked tiles: it is rebuilt from them whenever a tile changes —
//! inside each tile from the polygons' neighbour indices, across tiles by matching portal edges on
//! facing sides, and to the links by snapping each end to the nearest polygon within the link's
//! radius.

use glam::Vec3;

use crate::config::{AgentType, BakeSettings, LinkDesc, LinkKind, QueryFilter};
use crate::detail::surface_height;
use crate::polymesh::{SIDE_NX, SIDE_NZ, SIDE_PX, SIDE_PZ};
use crate::tile::{NavTile, tile_counts};

/// A polygon, or one direction of an off-mesh link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PolyRef(pub u64);

impl PolyRef {
    const OFFMESH: u32 = u32::MAX;

    /// Polygon `poly` of tile `tile`.
    pub fn new(tile: u32, poly: u32) -> Self {
        Self(((tile as u64) << 32) | poly as u64)
    }

    /// Off-mesh connection `index`.
    pub fn offmesh(index: u32) -> Self {
        Self::new(Self::OFFMESH, index)
    }

    /// The tile index.
    pub fn tile(self) -> u32 {
        (self.0 >> 32) as u32
    }

    /// The polygon (or connection) index.
    pub fn poly(self) -> u32 {
        self.0 as u32
    }

    /// Whether this is an off-mesh connection.
    pub fn is_offmesh(self) -> bool {
        self.tile() == Self::OFFMESH
    }
}

/// An edge of a polygon leading somewhere.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link {
    /// Where it leads.
    pub to: PolyRef,
    /// The polygon's edge, or `0xff` for an off-mesh connection.
    pub edge: u8,
    /// The part of the edge that is shared, as parameters from its first vertex.
    pub tmin: f32,
    /// See [`Link::tmin`].
    pub tmax: f32,
}

/// One direction of an off-mesh link, snapped to the mesh.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OffMeshConn {
    /// Index into [`NavMesh::links`].
    pub link: u32,
    /// Taken from its end to its start.
    pub reverse: bool,
    /// The polygon it leaves from.
    pub from_poly: PolyRef,
    /// The polygon it lands on.
    pub to_poly: PolyRef,
    /// Where it leaves, on the mesh.
    pub from: Vec3,
    /// Where it lands, on the mesh.
    pub to: Vec3,
}

/// A walking agent's navigation mesh.
#[derive(Debug, Clone)]
pub struct NavMesh {
    /// The agent it was baked for.
    pub agent: AgentType,
    /// The agent's index among the scene's agent types (for links' agent masks).
    pub agent_index: u32,
    /// How it was baked.
    pub settings: BakeSettings,
    /// Tiles along x.
    pub tiles_x: i32,
    /// Tiles along z.
    pub tiles_z: i32,
    /// Every tile, row by row.
    pub tiles: Vec<NavTile>,
    /// The navigation version at which each tile was last baked.
    pub versions: Vec<u64>,
    /// Every link this agent may use: the scene's, then those generated from ledges.
    pub links: Vec<LinkDesc>,
    /// Each link's directions, snapped.
    pub conns: Vec<OffMeshConn>,
    adj: Vec<Vec<Vec<Link>>>,
    bounds: Vec<Vec<(Vec3, Vec3)>>,
}

impl NavMesh {
    /// Moves the mesh by `-delta` with the rest of the world (a floating origin's rebase, Phase
    /// 55c): every vertex, link, connection and bound, and the baked bounds its tiles are laid
    /// out from, so a query asked `delta` closer to the origin answers the same.
    pub fn shift_origin(&mut self, delta: Vec3) {
        self.settings.bounds_min -= delta;
        self.settings.bounds_max -= delta;
        for tile in &mut self.tiles {
            for v in &mut tile.verts {
                *v -= delta;
            }
            for detail in &mut tile.details {
                for v in &mut detail.verts {
                    *v -= delta;
                }
            }
            for ledge in &mut tile.ledges {
                ledge.point -= delta;
            }
        }
        for link in &mut self.links {
            link.start -= delta;
            link.end -= delta;
        }
        for conn in &mut self.conns {
            conn.from -= delta;
            conn.to -= delta;
        }
        for tile in &mut self.bounds {
            for (min, max) in tile {
                *min -= delta;
                *max -= delta;
            }
        }
    }

    /// A mesh over baked tiles (one per tile position, row by row). Call [`NavMesh::connect`]
    /// before querying it.
    pub fn new(
        agent: AgentType,
        agent_index: u32,
        settings: BakeSettings,
        tiles: Vec<NavTile>,
    ) -> Self {
        let (tiles_x, tiles_z) = tile_counts(&settings);
        let n = tiles.len();
        Self {
            agent,
            agent_index,
            settings,
            tiles_x,
            tiles_z,
            tiles,
            versions: vec![0; n],
            links: Vec::new(),
            conns: Vec::new(),
            adj: Vec::new(),
            bounds: Vec::new(),
        }
    }

    /// The width of a tile in metres.
    pub fn tile_world_size(&self) -> f32 {
        self.settings.tile_size.max(1) as f32 * self.settings.cell_size
    }

    /// How many polygons in all.
    pub fn poly_count(&self) -> usize {
        self.tiles.iter().map(|t| t.polys.len()).sum()
    }

    /// The tiles whose columns overlap the box in x and z, row by row.
    pub fn tiles_in(&self, min: Vec3, max: Vec3) -> impl Iterator<Item = usize> + '_ {
        let size = self.tile_world_size();
        let o = self.settings.bounds_min;
        let tx0 = (((min.x - o.x) / size).floor() as i32).clamp(0, self.tiles_x - 1);
        let tx1 = (((max.x - o.x) / size).floor() as i32).clamp(0, self.tiles_x - 1);
        let tz0 = (((min.z - o.z) / size).floor() as i32).clamp(0, self.tiles_z - 1);
        let tz1 = (((max.z - o.z) / size).floor() as i32).clamp(0, self.tiles_z - 1);
        (tz0..=tz1).flat_map(move |tz| (tx0..=tx1).map(move |tx| (tx + tz * self.tiles_x) as usize))
    }

    /// The links out of a polygon or connection.
    pub fn links_of(&self, r: PolyRef) -> &[Link] {
        if r.is_offmesh() {
            return &[];
        }
        self.adj
            .get(r.tile() as usize)
            .and_then(|t| t.get(r.poly() as usize))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// A polygon's area; for a connection, its link's area.
    pub fn area_of(&self, r: PolyRef) -> u8 {
        if r.is_offmesh() {
            let c = &self.conns[r.poly() as usize];
            return self.links[c.link as usize].area;
        }
        self.tiles[r.tile() as usize].polys[r.poly() as usize].area
    }

    /// A polygon's corners.
    pub fn corners(&self, r: PolyRef) -> Vec<Vec3> {
        self.tiles[r.tile() as usize]
            .poly_verts(r.poly() as usize)
            .collect()
    }

    /// A polygon's bounds, including its detail.
    pub fn poly_bounds(&self, r: PolyRef) -> (Vec3, Vec3) {
        self.bounds[r.tile() as usize][r.poly() as usize]
    }

    /// Whether a ref names a polygon or connection that exists.
    pub fn is_valid(&self, r: PolyRef) -> bool {
        if r.is_offmesh() {
            return (r.poly() as usize) < self.conns.len();
        }
        self.tiles
            .get(r.tile() as usize)
            .is_some_and(|t| (r.poly() as usize) < t.polys.len())
    }

    /// Rebuilds every adjacency: inside tiles, across tiles, and to `scene_links` (those this
    /// agent may use) and the links generated from ledges.
    pub fn connect(&mut self, scene_links: &[LinkDesc]) {
        self.bounds = self
            .tiles
            .iter()
            .map(|t| (0..t.polys.len()).map(|p| t.poly_bounds(p)).collect())
            .collect();
        self.adj = self
            .tiles
            .iter()
            .map(|t| vec![Vec::new(); t.polys.len()])
            .collect();
        for ti in 0..self.tiles.len() {
            self.connect_internal(ti);
            self.connect_external(ti);
        }
        // Links: the scene's, then generated ones.
        let bit = 1u64 << self.agent_index.min(63);
        self.links = scene_links
            .iter()
            .filter(|l| l.agents & bit != 0)
            .cloned()
            .collect();
        let generated = self.generate_links();
        self.links.extend(generated);
        let mut conns = Vec::new();
        for (i, link) in self.links.iter().enumerate() {
            let ext = Vec3::new(
                link.radius,
                link.radius + self.agent.step_height,
                link.radius,
            );
            let (Some((sp, spos)), Some((ep, epos))) = (
                self.find_nearest(link.start, ext, None),
                self.find_nearest(link.end, ext, None),
            ) else {
                continue;
            };
            conns.push(OffMeshConn {
                link: i as u32,
                reverse: false,
                from_poly: sp,
                to_poly: ep,
                from: spos,
                to: epos,
            });
            if link.bidirectional {
                conns.push(OffMeshConn {
                    link: i as u32,
                    reverse: true,
                    from_poly: ep,
                    to_poly: sp,
                    from: epos,
                    to: spos,
                });
            }
        }
        self.conns = conns;
        for (c, conn) in self.conns.iter().enumerate() {
            self.adj[conn.from_poly.tile() as usize][conn.from_poly.poly() as usize].push(Link {
                to: PolyRef::offmesh(c as u32),
                edge: 0xff,
                tmin: 0.0,
                tmax: 0.0,
            });
        }
    }

    fn connect_internal(&mut self, ti: usize) {
        let tile = &self.tiles[ti];
        for (p, poly) in tile.polys.iter().enumerate() {
            for e in 0..poly.count as usize {
                if let Some(q) = poly.internal_neighbour(e) {
                    self.adj[ti][p].push(Link {
                        to: PolyRef::new(ti as u32, q as u32),
                        edge: e as u8,
                        tmin: 0.0,
                        tmax: 1.0,
                    });
                }
            }
        }
    }

    fn connect_external(&mut self, ti: usize) {
        let tx = ti as i32 % self.tiles_x;
        let tz = ti as i32 / self.tiles_x;
        let tolerance = self.agent.step_height + self.settings.cell_height * 2.0;
        for (side, dx, dz, opposite) in [
            (SIDE_PX, 1, 0, SIDE_NX),
            (SIDE_PZ, 0, 1, SIDE_NZ),
            (SIDE_NX, -1, 0, SIDE_PX),
            (SIDE_NZ, 0, -1, SIDE_PZ),
        ] {
            let (nx, nz) = (tx + dx, tz + dz);
            if nx < 0 || nz < 0 || nx >= self.tiles_x || nz >= self.tiles_z {
                continue;
            }
            let ni = (nx + nz * self.tiles_x) as usize;
            // Along the shared line, positions are measured in z for x sides and x for z sides.
            let along = |v: Vec3| {
                if side == SIDE_PX || side == SIDE_NX {
                    v.z
                } else {
                    v.x
                }
            };
            let tile = &self.tiles[ti];
            let other = &self.tiles[ni];
            let mut found = Vec::new();
            for (p, poly) in tile.polys.iter().enumerate() {
                let n = poly.count as usize;
                for e in 0..n {
                    if poly.portal_side(e) != Some(side) {
                        continue;
                    }
                    let a = tile.verts[poly.verts[e] as usize];
                    let b = tile.verts[poly.verts[(e + 1) % n] as usize];
                    let (ua, ub) = (along(a), along(b));
                    if (ub - ua).abs() < 1e-6 {
                        continue;
                    }
                    for (q, op) in other.polys.iter().enumerate() {
                        let m = op.count as usize;
                        for f in 0..m {
                            if op.portal_side(f) != Some(opposite) {
                                continue;
                            }
                            let c = other.verts[op.verts[f] as usize];
                            let d = other.verts[op.verts[(f + 1) % m] as usize];
                            let (uc, ud) = (along(c), along(d));
                            let lo = ua.min(ub).max(uc.min(ud));
                            let hi = ua.max(ub).min(uc.max(ud));
                            if hi - lo < 0.01 {
                                continue;
                            }
                            // Heights must meet over the shared part.
                            let y_on = |p0: Vec3, p1: Vec3, u: f32| {
                                let (u0, u1) = (along(p0), along(p1));
                                p0.y + (p1.y - p0.y) * ((u - u0) / (u1 - u0))
                            };
                            let ok = [lo, hi]
                                .iter()
                                .all(|&u| (y_on(a, b, u) - y_on(c, d, u)).abs() <= tolerance);
                            if !ok {
                                continue;
                            }
                            let t0 = (lo - ua) / (ub - ua);
                            let t1 = (hi - ua) / (ub - ua);
                            found.push((
                                p,
                                Link {
                                    to: PolyRef::new(ni as u32, q as u32),
                                    edge: e as u8,
                                    tmin: t0.min(t1).clamp(0.0, 1.0),
                                    tmax: t0.max(t1).clamp(0.0, 1.0),
                                },
                            ));
                        }
                    }
                }
            }
            for (p, link) in found {
                self.adj[ti][p].push(link);
            }
        }
    }

    /// Drop and climb links from the tiles' ledges to the floor below them.
    fn generate_links(&self) -> Vec<LinkDesc> {
        let agent = &self.agent;
        let max_h = agent.drop_height.max(agent.climb_height);
        if max_h <= 0.0 {
            return Vec::new();
        }
        let reach = agent.radius + self.settings.cell_size * 2.0;
        let mut out = Vec::new();
        for tile in &self.tiles {
            for ledge in &tile.ledges {
                let q = ledge.point + ledge.outward * reach;
                let top = ledge.point.y - agent.step_height - 0.05;
                let bottom = ledge.point.y - max_h;
                let min = Vec3::new(q.x - agent.radius, bottom, q.z - agent.radius);
                let max = Vec3::new(q.x + agent.radius, top, q.z + agent.radius);
                let mut best: Option<(f32, Vec3)> = None;
                for ti in self.tiles_in(min, max) {
                    for p in 0..self.tiles[ti].polys.len() {
                        let r = PolyRef::new(ti as u32, p as u32);
                        let (bmin, bmax) = self.poly_bounds(r);
                        if bmax.x < min.x || bmin.x > max.x || bmax.z < min.z || bmin.z > max.z {
                            continue;
                        }
                        if bmax.y < bottom || bmin.y > top {
                            continue;
                        }
                        let (point, inside) = self.closest_point_on_poly(r, q);
                        if !inside
                            && ((point.x - q.x).powi(2) + (point.z - q.z).powi(2)).sqrt()
                                > agent.radius
                        {
                            continue;
                        }
                        if point.y > top || point.y < bottom {
                            continue;
                        }
                        if best.is_none_or(|(y, _)| point.y > y) {
                            best = Some((point.y, point));
                        }
                    }
                }
                let Some((y, land)) = best else { continue };
                let drop = ledge.point.y - y;
                let start = ledge.point - ledge.outward * 0.05;
                let link = if agent.climb_height > 0.0 && drop <= agent.climb_height {
                    LinkDesc {
                        radius: 0.5,
                        ..LinkDesc::new(start, land, LinkKind::Climb, true)
                    }
                } else if agent.drop_height > 0.0 && drop <= agent.drop_height {
                    LinkDesc {
                        radius: 0.5,
                        ..LinkDesc::new(start, land, LinkKind::Drop, false)
                    }
                } else {
                    continue;
                };
                out.push(link);
            }
        }
        out
    }

    /// The floor height of a polygon at `(x, z)`: from its detail mesh, or from its plane at the
    /// nearest corner when the detail does not cover the point.
    pub fn poly_height(&self, r: PolyRef, x: f32, z: f32) -> f32 {
        let tile = &self.tiles[r.tile() as usize];
        let p = r.poly() as usize;
        if let Some(d) = tile.details.get(p)
            && let Some(h) = surface_height(&d.verts, &d.tris, x, z)
        {
            return h;
        }
        // Outside the detail (numerically): the height of the nearest detail triangle's
        // nearest point, approximated by the nearest vertex.
        let mut best = (f32::INFINITY, 0.0);
        let verts: Vec<Vec3> = match tile.details.get(p) {
            Some(d) if !d.verts.is_empty() => d.verts.clone(),
            _ => tile.poly_verts(p).collect(),
        };
        for v in verts {
            let d = (v.x - x).powi(2) + (v.z - z).powi(2);
            if d < best.0 {
                best = (d, v.y);
            }
        }
        best.1
    }

    /// The point of a polygon nearest `p` in the plane, at the floor's height, and whether `p`
    /// is over the polygon.
    pub fn closest_point_on_poly(&self, r: PolyRef, p: Vec3) -> (Vec3, bool) {
        let c = self.corners(r);
        let n = c.len();
        // Inside, or within a tenth of a millimetre of an edge (points on a shared edge or a
        // path hugging a wall are on the boundary, give or take the last bit).
        let inside = (0..n).all(|i| {
            let a = c[i];
            let b = c[(i + 1) % n];
            let ex = b.x - a.x;
            let ez = b.z - a.z;
            let len = (ex * ex + ez * ez).sqrt();
            ex * (p.z - a.z) - ez * (p.x - a.x) >= -1e-4 * len
        });
        if inside {
            return (Vec3::new(p.x, self.poly_height(r, p.x, p.z), p.z), true);
        }
        let mut best = (f32::INFINITY, p);
        for i in 0..n {
            let a = c[i];
            let b = c[(i + 1) % n];
            let ex = b.x - a.x;
            let ez = b.z - a.z;
            let len2 = ex * ex + ez * ez;
            let t = if len2 > 0.0 {
                (((p.x - a.x) * ex + (p.z - a.z) * ez) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = a + (b - a) * t;
            let d = (q.x - p.x).powi(2) + (q.z - p.z).powi(2);
            if d < best.0 {
                best = (d, q);
            }
        }
        let q = best.1;
        (Vec3::new(q.x, self.poly_height(r, q.x, q.z), q.z), false)
    }

    /// The polygon nearest `center` within the box of half-size `extents`, and the nearest point
    /// on it. A point over a polygon and within the step height of its floor counts as on it.
    /// With a filter, only polygons it lets in are considered.
    pub fn find_nearest(
        &self,
        center: Vec3,
        extents: Vec3,
        filter: Option<&QueryFilter>,
    ) -> Option<(PolyRef, Vec3)> {
        let min = center - extents;
        let max = center + extents;
        let mut best: Option<(f32, PolyRef, Vec3)> = None;
        for ti in self.tiles_in(min, max) {
            for p in 0..self.tiles[ti].polys.len() {
                let r = PolyRef::new(ti as u32, p as u32);
                if let Some(f) = filter
                    && !f.passable(self.area_of(r))
                {
                    continue;
                }
                let (bmin, bmax) = self.poly_bounds(r);
                if bmax.x < min.x
                    || bmin.x > max.x
                    || bmax.y < min.y
                    || bmin.y > max.y
                    || bmax.z < min.z
                    || bmin.z > max.z
                {
                    continue;
                }
                let (point, inside) = self.closest_point_on_poly(r, center);
                if (point.y - center.y).abs() > extents.y {
                    continue;
                }
                let d = if inside {
                    let dy = (point.y - center.y).abs() - self.agent.step_height;
                    if dy > 0.0 { dy * dy } else { 0.0 }
                } else {
                    (point - center).length_squared()
                };
                if best.is_none_or(|(bd, ..)| d < bd) {
                    best = Some((d, r, point));
                }
            }
        }
        best.map(|(_, r, p)| (r, p))
    }

    /// The floor height nearest `p.y` among the polygons under `p`, within `max_dist`.
    pub fn floor_height(&self, p: Vec3, max_dist: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        for ti in self.tiles_in(p, p) {
            for q in 0..self.tiles[ti].polys.len() {
                let r = PolyRef::new(ti as u32, q as u32);
                let (bmin, bmax) = self.poly_bounds(r);
                if p.x < bmin.x || p.x > bmax.x || p.z < bmin.z || p.z > bmax.z {
                    continue;
                }
                let (point, inside) = self.closest_point_on_poly(r, p);
                if !inside || (point.y - p.y).abs() > max_dist {
                    continue;
                }
                if best.is_none_or(|h| (point.y - p.y).abs() < (h - p.y).abs()) {
                    best = Some(point.y);
                }
            }
        }
        best
    }

    /// The part of the edge between `from` and its neighbour `to` that is shared, as the left
    /// and right points seen walking from `from` into `to`. For a connection, both are its
    /// point on the mesh.
    pub fn portal(&self, from: PolyRef, to: PolyRef) -> Option<(Vec3, Vec3)> {
        if to.is_offmesh() {
            let c = &self.conns[to.poly() as usize];
            return Some((c.from, c.from));
        }
        if from.is_offmesh() {
            let c = &self.conns[from.poly() as usize];
            return Some((c.to, c.to));
        }
        let link = self.links_of(from).iter().find(|l| l.to == to)?;
        let tile = &self.tiles[from.tile() as usize];
        let poly = &tile.polys[from.poly() as usize];
        let n = poly.count as usize;
        let e = link.edge as usize;
        let a = tile.verts[poly.verts[e] as usize];
        let b = tile.verts[poly.verts[(e + 1) % n] as usize];
        let right = a + (b - a) * link.tmin;
        let left = a + (b - a) * link.tmax;
        Some((left, right))
    }

    /// The links out of `r`, with an off-mesh connection's exit included.
    pub fn neighbours(&self, r: PolyRef) -> Vec<PolyRef> {
        if r.is_offmesh() {
            return vec![self.conns[r.poly() as usize].to_poly];
        }
        self.links_of(r).iter().map(|l| l.to).collect()
    }

    /// Whether any tile under the path's segments was baked after `version`.
    pub fn changed_since(&self, points: &[Vec3], version: u64) -> bool {
        if points.is_empty() {
            return false;
        }
        for w in 0..points.len() {
            let a = points[w];
            let b = points[(w + 1).min(points.len() - 1)];
            if self
                .tiles_in(a.min(b), a.max(b))
                .any(|t| self.versions[t] > version)
            {
                return true;
            }
        }
        false
    }
}
