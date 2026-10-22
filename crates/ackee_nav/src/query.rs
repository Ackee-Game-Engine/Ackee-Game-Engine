//! Queries on a walking agent's mesh: paths, raycasts along the floor, random points.
//!
//! A path is found in two steps. A* over polygons finds the corridor: the polygons to walk
//! through, with nodes at the middle of the edge each polygon was entered by and the open list
//! ordered by cost and then by node number, so equal costs always break the same way. A funnel
//! over the corridor's portals then pulls the string tight — the "simple stupid funnel" — cut at
//! every off-mesh link, whose two ends are handed back as points flagged with the link.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

use glam::Vec3;

use crate::config::{LinkKind, MAX_VERTS_PER_POLY, QueryFilter};
use crate::navmesh::{NavMesh, PolyRef};

/// The first point of a path.
pub const POINT_START: u32 = 1;
/// The last point of a path.
pub const POINT_END: u32 = 2;
/// A link starts here; the next point is where it lands.
pub const POINT_LINK: u32 = 4;

/// One corner of a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathPoint {
    /// Where.
    pub pos: Vec3,
    /// [`POINT_START`], [`POINT_END`], [`POINT_LINK`].
    pub flags: u32,
    /// For a [`POINT_LINK`] point: the link's kind and the game's id for it.
    pub link: Option<(LinkKind, u64)>,
}

/// A path: its corners and whether it stops short of the goal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Path {
    /// Corners from start to end.
    pub points: Vec<PathPoint>,
    /// The goal could not be reached; the path ends at the nearest point that can.
    pub partial: bool,
    /// The polygons walked through.
    pub corridor: Vec<PolyRef>,
}

/// Where a raycast along the floor stopped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RaycastHit {
    /// Whether it met a wall before the end.
    pub hit: bool,
    /// How far along the segment it got, 0 to 1.
    pub t: f32,
    /// The point it stopped at.
    pub point: Vec3,
    /// The wall's normal in the plane, facing back into the floor, when it hit one.
    pub normal: Vec3,
}

/// A deterministic random stream (SplitMix64).
#[derive(Debug, Clone, Copy)]
pub struct Rng(pub u64);

impl Rng {
    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `[0, 1)`.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }
}

const NONE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy)]
struct Node {
    poly: PolyRef,
    parent: u32,
    pos: Vec3,
    g: f32,
    f: f32,
    closed: bool,
}

/// Reusable search state; a query allocates only when this grows.
#[derive(Debug, Default)]
pub struct NavQuery {
    nodes: Vec<Node>,
    map: HashMap<PolyRef, u32>,
    open: BinaryHeap<Reverse<(u32, u32)>>,
    /// The most nodes a search may open before it settles for a partial path.
    pub max_nodes: usize,
}

fn tri2(a: Vec3, b: Vec3, c: Vec3) -> f32 {
    (b.x - a.x) * (c.z - a.z) - (b.z - a.z) * (c.x - a.x)
}

fn same_xz(a: Vec3, b: Vec3) -> bool {
    (a.x - b.x).abs() < 1e-5 && (a.z - b.z).abs() < 1e-5
}

fn dist(a: Vec3, b: Vec3) -> f32 {
    (b - a).length()
}

/// Pulls a string from `start` through `portals` (left, right) to `goal`. Returns the corners
/// after `start`, ending with `goal`.
pub fn funnel(start: Vec3, portals: &[(Vec3, Vec3)], goal: Vec3) -> Vec<Vec3> {
    let mut list: Vec<(Vec3, Vec3)> = portals.to_vec();
    list.push((goal, goal));
    let mut out = Vec::new();
    let mut apex = start;
    let mut left = start;
    let mut right = start;
    let (mut left_i, mut right_i) = (0usize, 0usize);
    let mut i = 0usize;
    let mut guard = 0;
    while i < list.len() {
        guard += 1;
        if guard > 4 * list.len() + 64 {
            break;
        }
        let (pl, pr) = list[i];
        // Tighten the right side.
        if tri2(apex, right, pr) >= 0.0 {
            if same_xz(apex, right) || tri2(apex, left, pr) < 0.0 {
                right = pr;
                right_i = i;
            } else {
                apex = left;
                if out.last().is_none_or(|&p: &Vec3| !same_xz(p, apex)) {
                    out.push(apex);
                }
                let at = left_i;
                left = apex;
                right = apex;
                left_i = at;
                right_i = at;
                i = at + 1;
                continue;
            }
        }
        // Tighten the left side.
        if tri2(apex, left, pl) <= 0.0 {
            if same_xz(apex, left) || tri2(apex, right, pl) > 0.0 {
                left = pl;
                left_i = i;
            } else {
                apex = right;
                if out.last().is_none_or(|&p: &Vec3| !same_xz(p, apex)) {
                    out.push(apex);
                }
                let at = right_i;
                left = apex;
                right = apex;
                left_i = at;
                right_i = at;
                i = at + 1;
                continue;
            }
        }
        i += 1;
    }
    if out
        .last()
        .is_none_or(|&p: &Vec3| !same_xz(p, goal) || (p.y - goal.y).abs() > 1e-4)
    {
        out.push(goal);
    }
    out
}

impl NavQuery {
    /// Empty scratch with room for 8,192 nodes.
    pub fn new() -> Self {
        Self {
            max_nodes: 8192,
            ..Self::default()
        }
    }

    fn passable(mesh: &NavMesh, filter: &QueryFilter, r: PolyRef) -> bool {
        if r.is_offmesh() {
            let c = &mesh.conns[r.poly() as usize];
            let l = &mesh.links[c.link as usize];
            return l.enabled
                && filter.excluded_links & l.kind.bit() == 0
                && filter.passable(l.area);
        }
        filter.passable(mesh.area_of(r))
    }

    fn step_cost(mesh: &NavMesh, filter: &QueryFilter, through: PolyRef, a: Vec3, b: Vec3) -> f32 {
        if through.is_offmesh() {
            let c = &mesh.conns[through.poly() as usize];
            let l = &mesh.links[c.link as usize];
            return filter.cost(l.area, dist(a, b)) * l.cost.max(0.0);
        }
        filter.cost(mesh.area_of(through), dist(a, b))
    }

    /// The corridor from `start_ref` at `start` to `end_ref` at `end`, and whether it reached.
    pub fn find_corridor(
        &mut self,
        mesh: &NavMesh,
        filter: &QueryFilter,
        start_ref: PolyRef,
        start: Vec3,
        end_ref: PolyRef,
        end: Vec3,
    ) -> (Vec<PolyRef>, bool) {
        self.nodes.clear();
        self.map.clear();
        self.open.clear();
        let max_nodes = if self.max_nodes == 0 {
            8192
        } else {
            self.max_nodes
        };
        let hscale = filter.min_cost() * 0.999;
        let h0 = dist(start, end) * hscale;
        self.nodes.push(Node {
            poly: start_ref,
            parent: NONE,
            pos: start,
            g: 0.0,
            f: h0,
            closed: false,
        });
        self.map.insert(start_ref, 0);
        self.open.push(Reverse((h0.to_bits(), 0)));
        let mut best = 0u32;
        let mut best_h = h0;
        let mut reached = start_ref == end_ref;
        let mut goal_node = if reached { Some(0) } else { None };
        while let Some(Reverse((fbits, ni))) = self.open.pop() {
            let node = self.nodes[ni as usize];
            if node.closed || node.f.to_bits() != fbits {
                continue;
            }
            self.nodes[ni as usize].closed = true;
            if node.poly == end_ref {
                reached = true;
                goal_node = Some(ni);
                break;
            }
            for next in mesh.neighbours(node.poly) {
                if !Self::passable(mesh, filter, next) {
                    continue;
                }
                let Some((l, r)) = mesh.portal(node.poly, next) else {
                    continue;
                };
                let pos = (l + r) * 0.5;
                let mut g = node.g + Self::step_cost(mesh, filter, node.poly, node.pos, pos);
                let h = if next == end_ref {
                    g += Self::step_cost(mesh, filter, next, pos, end);
                    0.0
                } else {
                    dist(pos, end) * hscale
                };
                let f = g + h;
                match self.map.get(&next).copied() {
                    Some(existing) => {
                        let e = &mut self.nodes[existing as usize];
                        if g >= e.g {
                            continue;
                        }
                        e.g = g;
                        e.f = f;
                        e.parent = ni;
                        e.pos = pos;
                        e.closed = false;
                        self.open.push(Reverse((f.to_bits(), existing)));
                        if h < best_h {
                            best_h = h;
                            best = existing;
                        }
                    }
                    None => {
                        if self.nodes.len() >= max_nodes {
                            continue;
                        }
                        let id = self.nodes.len() as u32;
                        self.nodes.push(Node {
                            poly: next,
                            parent: ni,
                            pos,
                            g,
                            f,
                            closed: false,
                        });
                        self.map.insert(next, id);
                        self.open.push(Reverse((f.to_bits(), id)));
                        if h < best_h {
                            best_h = h;
                            best = id;
                        }
                    }
                }
            }
        }
        let last = goal_node.unwrap_or(best);
        let mut corridor = Vec::new();
        let mut at = last;
        while at != NONE {
            corridor.push(self.nodes[at as usize].poly);
            at = self.nodes[at as usize].parent;
        }
        corridor.reverse();
        // A partial corridor should not end on a link that leads nowhere nearer.
        while corridor.len() > 1 && corridor.last().is_some_and(|r| r.is_offmesh()) {
            corridor.pop();
        }
        (corridor, reached)
    }

    /// The path from `start` to `end`, each snapped to the mesh within `extents`.
    pub fn find_path(
        &mut self,
        mesh: &NavMesh,
        filter: &QueryFilter,
        start: Vec3,
        end: Vec3,
        extents: Vec3,
    ) -> Option<Path> {
        let (sref, spos) = mesh.find_nearest(start, extents, Some(filter))?;
        let (eref, epos, end_found) = match mesh.find_nearest(end, extents, Some(filter)) {
            Some((r, p)) => (r, p, true),
            None => (sref, spos, false),
        };
        let (corridor, reached) = self.find_corridor(mesh, filter, sref, spos, eref, epos);
        let reached = reached && end_found;
        let goal = if reached {
            epos
        } else {
            let last = *corridor.last()?;
            mesh.closest_point_on_poly(last, end).0
        };
        let points = string_pull(mesh, &corridor, spos, goal);
        Some(Path {
            points,
            partial: !reached,
            corridor,
        })
    }

    /// Walks the floor from `start` (on `start_ref`) towards `end`, stopping at the first wall.
    ///
    /// A ray that leaves a polygon through one of its vertices (as a walker's does from the
    /// corner of a path, or one passing a corner exactly) goes round the polygons sharing that
    /// vertex for the one it enters, and only stops there when none of them lets it on.
    pub fn raycast(
        &self,
        mesh: &NavMesh,
        filter: &QueryFilter,
        start_ref: PolyRef,
        start: Vec3,
        end: Vec3,
    ) -> RaycastHit {
        let mut cur = start_ref;
        let dx = end.x - start.x;
        let dz = end.z - start.z;
        let length = (dx * dx + dz * dz).sqrt();
        // A millimetre along the ray, as a fraction of it: how close two crossings count as
        // one (a vertex), and how far outside a polygon the ray may start.
        let tie = (1e-3 / length.max(1e-6)).max(1e-4);
        let mut last_t = 0.0f32;
        // The polygons tried at the point the ray is at, so going round a vertex ends.
        let mut round = [start_ref; 16];
        let mut round_count = 0;
        for _ in 0..4096 {
            let c = mesh.corners(cur);
            let n = c.len();
            let (mut tmin, mut tmax) = (0.0f32, 1.0f32);
            let mut exit = None;
            let mut outside = false;
            // Every edge the ray leaves through, with where: a ray through a vertex leaves
            // through both of the vertex's edges at once, and the way on is the one that is
            // not a wall.
            let mut leaving = [(0usize, 0.0f32); MAX_VERTS_PER_POLY];
            let mut leaving_count = 0;
            for i in 0..n {
                let a = c[i];
                let b = c[(i + 1) % n];
                let ex = b.x - a.x;
                let ez = b.z - a.z;
                let num = ex * (start.z - a.z) - ez * (start.x - a.x);
                let den = ex * dz - ez * dx;
                // Along the edge: the whole ray comes less than a millimetre nearer it or
                // further from it. Then it crosses nowhere (a crossing worked out from two
                // numbers near nought would be anywhere), and it is out only if it starts out.
                let edge = (ex * ex + ez * ez).sqrt().max(1e-9);
                if den.abs() < 1e-3 * edge {
                    if num < -1e-3 * edge {
                        outside = true;
                        break;
                    }
                    continue;
                }
                let t = -num / den;
                if den < 0.0 {
                    if leaving_count < leaving.len() {
                        leaving[leaving_count] = (i, t);
                        leaving_count += 1;
                    }
                    if t < tmax {
                        tmax = t;
                        exit = Some(i);
                    }
                } else if t > tmin {
                    tmin = t;
                }
            }
            if outside || tmin > tmax + tie {
                let p = start + (end - start) * last_t;
                return RaycastHit {
                    hit: true,
                    t: last_t,
                    point: Vec3::new(p.x, mesh.poly_height(cur, p.x, p.z), p.z),
                    normal: Vec3::ZERO,
                };
            }
            let Some(e) = exit else {
                return RaycastHit {
                    hit: false,
                    t: 1.0,
                    point: Vec3::new(end.x, mesh.poly_height(cur, end.x, end.z), end.z),
                    normal: Vec3::ZERO,
                };
            };
            if tmax >= 1.0 {
                return RaycastHit {
                    hit: false,
                    t: 1.0,
                    point: Vec3::new(end.x, mesh.poly_height(cur, end.x, end.z), end.z),
                    normal: Vec3::ZERO,
                };
            }
            let tmax = tmax.max(last_t);
            if tmax > last_t + tie {
                round_count = 0;
            }
            if round_count < round.len() {
                round[round_count] = cur;
                round_count += 1;
            }
            last_t = tmax;
            let hit_p = start + (end - start) * tmax;
            let tried = &round[..round_count];
            // The neighbour across edge `k` where the ray crosses it (where on the edge, to
            // pick the right one across a tile seam), unless the ray has been there at this
            // point already.
            let across = |k: usize| {
                let a = c[k];
                let b = c[(k + 1) % n];
                let len2 = (b.x - a.x).powi(2) + (b.z - a.z).powi(2);
                let s = if len2 > 0.0 {
                    ((hit_p.x - a.x) * (b.x - a.x) + (hit_p.z - a.z) * (b.z - a.z)) / len2
                } else {
                    0.0
                };
                mesh.links_of(cur)
                    .iter()
                    .find(|l| {
                        l.edge as usize == k
                            && s >= l.tmin - 1e-3
                            && s <= l.tmax + 1e-3
                            && !l.to.is_offmesh()
                            && filter.passable(mesh.area_of(l.to))
                            && !tried.contains(&l.to)
                    })
                    .map(|l| l.to)
            };
            let mut next = across(e);
            if next.is_none() {
                // Out through a vertex: the other edge there may be the way on.
                next = leaving[..leaving_count]
                    .iter()
                    .filter(|&&(k, t)| k != e && t <= tmax + tie)
                    .find_map(|&(k, _)| across(k));
            }
            if next.is_none() {
                // At a vertex, and neither edge there lets it on from this polygon: the
                // polygon round the vertex that the ray goes on into, if any.
                let near = |v: Vec3| (v.x - hit_p.x).powi(2) + (v.z - hit_p.z).powi(2) < 1e-6;
                let vertex = [c[e], c[(e + 1) % n]].into_iter().find(|&v| near(v));
                if let Some(v) = vertex {
                    // Two millimetres on from the vertex.
                    let probe = hit_p + Vec3::new(dx, 0.0, dz) * (2e-3 / length.max(1e-6));
                    next = round_vertex(mesh, filter, cur, v, probe);
                }
            }
            match next {
                Some(to) => cur = to,
                None => {
                    let a = c[e];
                    let b = c[(e + 1) % n];
                    let ex = b.x - a.x;
                    let ez = b.z - a.z;
                    let len = (ex * ex + ez * ez).sqrt().max(1e-6);
                    return RaycastHit {
                        hit: true,
                        t: tmax,
                        point: Vec3::new(hit_p.x, mesh.poly_height(cur, hit_p.x, hit_p.z), hit_p.z),
                        // Inward: the wall faces back along the ray.
                        normal: Vec3::new(-ez / len, 0.0, ex / len),
                    };
                }
            }
        }
        RaycastHit {
            hit: true,
            t: last_t,
            point: start,
            normal: Vec3::ZERO,
        }
    }

    /// A random point on the mesh reachable from `start_ref` whose polygon is within `radius`
    /// of `center`, chosen by area from the seed.
    pub fn random_point(
        &mut self,
        mesh: &NavMesh,
        filter: &QueryFilter,
        start_ref: PolyRef,
        center: Vec3,
        radius: f32,
        seed: u64,
    ) -> Option<Vec3> {
        let mut rng = Rng(seed);
        let r2 = radius * radius;
        let mut seen: HashSet<PolyRef> = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back(start_ref);
        seen.insert(start_ref);
        let mut total = 0.0f32;
        let mut chosen = None;
        while let Some(r) = queue.pop_front() {
            if !r.is_offmesh() {
                let c = mesh.corners(r);
                let mut area = 0.0;
                for i in 1..c.len() - 1 {
                    area += tri2(c[0], c[i], c[i + 1]).abs() * 0.5;
                }
                total += area;
                if area > 0.0 && rng.next_f32() * total <= area {
                    chosen = Some(r);
                }
            }
            for next in mesh.neighbours(r) {
                if next.is_offmesh() || seen.contains(&next) || !Self::passable(mesh, filter, next)
                {
                    continue;
                }
                let Some((a, b)) = mesh.portal(r, next) else {
                    continue;
                };
                // The portal's nearest point to the centre must be inside the circle.
                let ex = b.x - a.x;
                let ez = b.z - a.z;
                let len2 = ex * ex + ez * ez;
                let t = if len2 > 0.0 {
                    (((center.x - a.x) * ex + (center.z - a.z) * ez) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let px = a.x + ex * t - center.x;
                let pz = a.z + ez * t - center.z;
                if px * px + pz * pz > r2 {
                    continue;
                }
                seen.insert(next);
                queue.push_back(next);
            }
        }
        let r = chosen?;
        let c = mesh.corners(r);
        // A triangle of the fan by area, then a point in it.
        let areas: Vec<f32> = (1..c.len() - 1)
            .map(|i| tri2(c[0], c[i], c[i + 1]).abs())
            .collect();
        let sum: f32 = areas.iter().sum();
        let mut pick = rng.next_f32() * sum;
        let mut k = 0;
        while k + 1 < areas.len() && pick > areas[k] {
            pick -= areas[k];
            k += 1;
        }
        let (a, b, d) = (c[0], c[k + 1], c[k + 2]);
        // A polygon the circle reaches can reach beyond it: a few tries for a point inside,
        // then the polygon's nearest point to the centre, which the circle holds.
        let inside = |p: Vec3| {
            let (dx, dz) = (p.x - center.x, p.z - center.z);
            dx * dx + dz * dz <= r2
        };
        for _ in 0..RANDOM_POINT_TRIES {
            let mut u = rng.next_f32();
            let mut v = rng.next_f32();
            if u + v > 1.0 {
                u = 1.0 - u;
                v = 1.0 - v;
            }
            let p = a + (b - a) * u + (d - a) * v;
            if inside(p) {
                return Some(Vec3::new(p.x, mesh.poly_height(r, p.x, p.z), p.z));
            }
        }
        let p = nearest_in_polygon(&c, center);
        Some(Vec3::new(p.x, mesh.poly_height(r, p.x, p.z), p.z))
    }
}

/// How many points [`NavQuery::random_point`] tries in its polygon before taking the nearest.
const RANDOM_POINT_TRIES: usize = 8;

/// The point of a convex polygon (`corners` in order, on the ground) nearest `to`, in x and z.
fn nearest_in_polygon(corners: &[Vec3], to: Vec3) -> Vec3 {
    let n = corners.len();
    let side = |i: usize| {
        let (a, b) = (corners[i], corners[(i + 1) % n]);
        (b.x - a.x) * (to.z - a.z) - (b.z - a.z) * (to.x - a.x)
    };
    let sides: Vec<f32> = (0..n).map(side).collect();
    if sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0) {
        return Vec3::new(to.x, 0.0, to.z);
    }
    let mut best = corners[0];
    let mut best_d2 = f32::INFINITY;
    for i in 0..n {
        let (a, b) = (corners[i], corners[(i + 1) % n]);
        let (ex, ez) = (b.x - a.x, b.z - a.z);
        let len2 = ex * ex + ez * ez;
        let t = if len2 > 0.0 {
            (((to.x - a.x) * ex + (to.z - a.z) * ez) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let p = Vec3::new(a.x + ex * t, 0.0, a.z + ez * t);
        let d2 = (p.x - to.x).powi(2) + (p.z - to.z).powi(2);
        if d2 < best_d2 {
            best = p;
            best_d2 = d2;
        }
    }
    best
}

/// Appends a corner, folding it into the previous one when they are the same place.
fn push_point(points: &mut Vec<PathPoint>, pos: Vec3, flags: u32, link: Option<(LinkKind, u64)>) {
    if let Some(last) = points.last_mut()
        && same_xz(last.pos, pos)
        && (last.pos.y - pos.y).abs() < 0.05
    {
        last.flags |= flags;
        if link.is_some() {
            last.link = link;
        }
        return;
    }
    points.push(PathPoint { pos, flags, link });
}

/// The corners of a corridor, cut at its links.
pub fn string_pull(
    mesh: &NavMesh,
    corridor: &[PolyRef],
    start: Vec3,
    goal: Vec3,
) -> Vec<PathPoint> {
    let mut points = vec![PathPoint {
        pos: start,
        flags: POINT_START,
        link: None,
    }];
    let mut apex = start;
    let mut portals: Vec<(Vec3, Vec3)> = Vec::new();
    let mut k = 0;
    while k + 1 < corridor.len() {
        let (a, b) = (corridor[k], corridor[k + 1]);
        if b.is_offmesh() {
            let c = mesh.conns[b.poly() as usize];
            let l = &mesh.links[c.link as usize];
            for p in funnel(apex, &portals, c.from) {
                push_point(&mut points, p, 0, None);
            }
            push_point(&mut points, c.from, POINT_LINK, Some((l.kind, l.id)));
            points.push(PathPoint {
                pos: c.to,
                flags: 0,
                link: None,
            });
            apex = c.to;
            portals.clear();
            k += 2;
            continue;
        }
        if let Some(p) = mesh.portal(a, b) {
            portals.push(p);
        }
        k += 1;
    }
    for p in funnel(apex, &portals, goal) {
        push_point(&mut points, p, 0, None);
    }
    if points.len() == 1 {
        points.push(PathPoint {
            pos: goal,
            flags: 0,
            link: None,
        });
    }
    let last = points.last_mut().expect("at least two points");
    last.flags |= POINT_END;
    points
}

/// The polygon round `vertex` (reached from `from` over the edges that meet at the vertex)
/// that `probe`, a point just past it, lies in: where a ray leaving `from` through the vertex
/// goes on. `None` when the probe is on none of them (the ray leaves the floor there).
fn round_vertex(
    mesh: &NavMesh,
    filter: &QueryFilter,
    from: PolyRef,
    vertex: Vec3,
    probe: Vec3,
) -> Option<PolyRef> {
    let near = |v: Vec3| (v.x - vertex.x).powi(2) + (v.z - vertex.z).powi(2) < 1e-6;
    let mut seen = vec![from];
    let mut next = 0;
    while next < seen.len() && seen.len() < 32 {
        let poly = seen[next];
        next += 1;
        let c = mesh.corners(poly);
        let n = c.len();
        if poly != from && inside_flat(&c, probe) {
            return Some(poly);
        }
        for k in 0..n {
            let (a, b) = (c[k], c[(k + 1) % n]);
            let s = if near(a) {
                0.0
            } else if near(b) {
                1.0
            } else {
                continue;
            };
            for l in mesh.links_of(poly) {
                if l.edge as usize == k
                    && s >= l.tmin - 1e-3
                    && s <= l.tmax + 1e-3
                    && !l.to.is_offmesh()
                    && filter.passable(mesh.area_of(l.to))
                    && !seen.contains(&l.to)
                {
                    seen.push(l.to);
                }
            }
        }
    }
    None
}

/// Whether `p` is inside a convex polygon (seen from above), or within a tenth of a
/// millimetre of it.
fn inside_flat(c: &[Vec3], p: Vec3) -> bool {
    let n = c.len();
    (0..n).all(|i| {
        let a = c[i];
        let b = c[(i + 1) % n];
        let ex = b.x - a.x;
        let ez = b.z - a.z;
        let edge = (ex * ex + ez * ez).sqrt().max(1e-9);
        ex * (p.z - a.z) - ez * (p.x - a.x) >= -1e-4 * edge
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_funnel_goes_straight_when_nothing_is_in_the_way() {
        let portals = [
            (Vec3::new(1.0, 0.0, 1.0), Vec3::new(1.0, 0.0, -1.0)),
            (Vec3::new(2.0, 0.0, 1.0), Vec3::new(2.0, 0.0, -1.0)),
        ];
        let out = funnel(Vec3::ZERO, &portals, Vec3::new(3.0, 0.0, 0.0));
        assert_eq!(out, vec![Vec3::new(3.0, 0.0, 0.0)]);
    }

    #[test]
    fn the_funnel_bends_round_a_corner() {
        // Walking +x, then the corridor turns to +z at x = 2; the inside corner is (2, 1)...
        // left is +z. Portals across the corridor: first a vertical edge at x = 1, then a
        // horizontal one at z = 2 whose right end is the inside corner (2, 2).
        let portals = [
            (Vec3::new(1.0, 0.0, 2.0), Vec3::new(1.0, 0.0, 0.0)),
            (Vec3::new(2.0, 0.0, 2.0), Vec3::new(4.0, 0.0, 2.0)),
        ];
        let out = funnel(Vec3::new(0.0, 0.0, 1.0), &portals, Vec3::new(3.0, 0.0, 5.0));
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0], Vec3::new(2.0, 0.0, 2.0));
    }

    #[test]
    fn the_random_stream_is_the_same_for_the_same_seed() {
        let mut a = Rng(7);
        let mut b = Rng(7);
        for _ in 0..16 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let x = Rng(7).next_f32();
        assert!((0.0..1.0).contains(&x));
    }
}
