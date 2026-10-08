//! Rooms and portals: what an interior's walls hide, left out of the frame during extraction
//! ([ADR 0064](../../../docs/adr/0064-rooms-and-portals.md)).
//!
//! An interior is divided into **rooms** -- boxes, one to an entity ([`Room`]) -- joined by
//! **portals**: the rectangles of its doorways, windows and stairwells ([`Portal`]), each open
//! or shut. Every frame the extraction finds the room the camera stands in and walks out
//! through the open portals it can see, narrowing the view's frustum to each portal's opening
//! as it goes ([`RoomGraph::visit`]). The rooms the walk reaches are drawn; the rest are left
//! out of the frame's packet, and with them their lights, shadow views, fog beams, decals, fog
//! volumes, reflection probes and particles ([`RoomVisit::keeps`]).
//!
//! What lies outside every room is **the outside**: the street, the terrain, a building's
//! shell, the floor slabs and the walls between rooms (a room is the space inside its walls).
//! It is always drawn. It is also a region of the walk like any room, whose portals are the
//! buildings' doors and windows: a camera outside every room starts there, and sees into the
//! rooms whose windows it can see.
//!
//! What is not culled, and why: the sun's (and the moon's) views and the ray scene. A culled
//! room's static meshes stay in the packet marked as culled, for the cascades, the rain
//! occlusion map, the acceleration structure and the voxel clipmap, because the sun can shine
//! through one window and out of another, and a mirror or a probe's ray can see what the
//! camera cannot. Terrains and foliage are outdoors and never room-culled.
//!
//! A scene without rooms, a camera without perspective and a renderer with culling switched
//! off ([`crate::Renderer::set_room_culling`]) cull nothing: the walk is not taken and every
//! test says keep.

use ackee_core::math::{Mat4, Vec3, Vec4};
use ackee_ecs::{Component, Entity, World};
use ackee_scene::format::{PortalDesc, RoomDesc};
use ackee_scene::hierarchy::render_transform;
use ackee_scene::{GlobalTransform, Interpolated, Transform};

use crate::gpu_scene::{Aabb, Frustum};

/// A room: a box in its entity's frame, the space inside an interior's walls
/// ([`RoomDesc`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Room {
    /// Half-extents in the entity's frame, in metres.
    pub half_extents: Vec3,
    /// The box's centre in the entity's frame.
    pub offset: Vec3,
}

impl Component for Room {}

impl Default for Room {
    fn default() -> Self {
        Self::from_desc(&RoomDesc::default())
    }
}

impl Room {
    pub fn from_desc(desc: &RoomDesc) -> Self {
        Self {
            half_extents: Vec3::from(desc.half_extents).abs(),
            offset: Vec3::from(desc.offset),
        }
    }
}

/// A portal: a rectangle of `size` in its entity's X and Y, facing along its Z, open or shut
/// ([`PortalDesc`]). Gameplay opens and closes it as `Portal.open`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Portal {
    /// Width and height of the opening, in the entity's frame.
    pub size: [f32; 2],
    /// Whether anything is seen through it.
    pub open: bool,
}

impl Component for Portal {}

impl Default for Portal {
    fn default() -> Self {
        Self::from_desc(&PortalDesc::default())
    }
}

impl Portal {
    pub fn from_desc(desc: &PortalDesc) -> Self {
        Self {
            size: [desc.size[0].abs(), desc.size[1].abs()],
            open: desc.open,
        }
    }
}

/// How far along its normal a portal looks for the room on each side: a wall up to two metres
/// thick with its portal set anywhere in it still finds both rooms.
const SIDE_PROBES: [f32; 5] = [0.05, 0.2, 0.4, 0.7, 1.0];
/// How close to a portal's plane, inside its opening, the eye counts as standing in it: there
/// it sees both ways with its whole frustum.
const DOORWAY: f32 = 0.15;
/// How far into a wall a thing may reach and still be in the room: a picture hung on it, a
/// table pushed against it.
const INSIDE_MARGIN: f32 = 0.1;
/// Each narrowed frustum is pushed out by this much, so that an edge exactly on a portal's
/// rim is not lost to rounding.
const NARROW_MARGIN: f32 = 0.01;
/// The deepest chain of portals the walk follows.
pub const MAX_PORTAL_DEPTH: usize = 32;
/// The most portal crossings one walk makes. A walk that would make more gives up and reaches
/// every room, which is what culling nothing looks like.
pub const MAX_PORTAL_STEPS: u32 = 4096;

/// A region of the walk: a room's index, or [`OUTSIDE`].
pub type Region = usize;
/// The region outside every room.
pub const OUTSIDE: Region = usize::MAX;

/// A room, placed in the world: an oriented box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomBox {
    /// The entity it came from, if any.
    pub entity: Option<Entity>,
    pub center: Vec3,
    /// The box's axes, unit length.
    pub axes: [Vec3; 3],
    /// Half-extents along `axes`, in world metres.
    pub half: Vec3,
    /// The box's world-space bounds.
    pub bounds: Aabb,
}

impl RoomBox {
    /// A box of `half_extents` in `transform`'s frame (whose scale scales it).
    pub fn new(entity: Option<Entity>, transform: Mat4, half_extents: Vec3) -> Self {
        let center = transform.w_axis.truncate();
        let columns = [transform.x_axis, transform.y_axis, transform.z_axis].map(|c| c.truncate());
        let lengths = Vec3::new(
            columns[0].length(),
            columns[1].length(),
            columns[2].length(),
        );
        let axes = [0, 1, 2].map(|i| columns[i].normalize_or(Vec3::AXES[i]));
        let half = half_extents.abs() * lengths;
        let extent = axes[0].abs() * half.x + axes[1].abs() * half.y + axes[2].abs() * half.z;
        Self {
            entity,
            center,
            axes,
            half,
            bounds: Aabb {
                min: center - extent,
                max: center + extent,
            },
        }
    }

    /// An axis-aligned box.
    pub fn aligned(entity: Option<Entity>, center: Vec3, half: Vec3) -> Self {
        Self::new(entity, Mat4::from_translation(center), half)
    }

    fn volume(&self) -> f32 {
        8.0 * self.half.x * self.half.y * self.half.z
    }

    /// Whether a point is inside, or within `margin` of it.
    pub fn contains(&self, point: Vec3, margin: f32) -> bool {
        let d = point - self.center;
        (0..3).all(|i| d.dot(self.axes[i]).abs() <= self.half[i] + margin)
    }

    /// Whether the box overlaps an axis-aligned one. Conservative: it tests the world's axes
    /// and the box's own, and not the nine edge crossings, so it may say yes to a box that
    /// only nearly touches a turned room.
    pub fn intersects(&self, other: &Aabb) -> bool {
        if !overlaps(&self.bounds, other) {
            return false;
        }
        let center = (other.min + other.max) * 0.5;
        let extent = (other.max - other.min) * 0.5;
        let d = center - self.center;
        (0..3).all(|i| {
            let axis = self.axes[i];
            let reach = extent.dot(axis.abs());
            d.dot(axis).abs() <= self.half[i] + reach
        })
    }
}

fn overlaps(a: &Aabb, b: &Aabb) -> bool {
    a.min.cmple(b.max).all() && b.min.cmple(a.max).all()
}

/// The corners of an axis-aligned box.
fn corners(aabb: &Aabb) -> [Vec3; 8] {
    let (a, b) = (aabb.min, aabb.max);
    [
        Vec3::new(a.x, a.y, a.z),
        Vec3::new(b.x, a.y, a.z),
        Vec3::new(a.x, b.y, a.z),
        Vec3::new(b.x, b.y, a.z),
        Vec3::new(a.x, a.y, b.z),
        Vec3::new(b.x, a.y, b.z),
        Vec3::new(a.x, b.y, b.z),
        Vec3::new(b.x, b.y, b.z),
    ]
}

/// A portal, placed in the world: its opening's four corners, in order around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortalQuad {
    pub entity: Option<Entity>,
    pub corners: [Vec3; 4],
    pub open: bool,
}

impl PortalQuad {
    /// A rectangle of `size` in `transform`'s X and Y, centred on it.
    pub fn new(entity: Option<Entity>, transform: Mat4, size: [f32; 2], open: bool) -> Self {
        let (w, h) = (size[0] * 0.5, size[1] * 0.5);
        let corners = [(-w, -h), (w, -h), (w, h), (-w, h)]
            .map(|(x, y)| transform.transform_point3(Vec3::new(x, y, 0.0)));
        Self {
            entity,
            corners,
            open,
        }
    }

    fn center(&self) -> Vec3 {
        (self.corners[0] + self.corners[1] + self.corners[2] + self.corners[3]) * 0.25
    }

    /// The side the portal faces: its entity's +Z.
    fn normal(&self) -> Vec3 {
        (self.corners[1] - self.corners[0])
            .cross(self.corners[3] - self.corners[0])
            .normalize_or_zero()
    }
}

/// A portal with the regions it joins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortalLink {
    pub quad: PortalQuad,
    pub center: Vec3,
    pub normal: Vec3,
    /// The region on the side the normal points to, and the one behind it.
    pub front: Region,
    pub back: Region,
    /// Half the opening's width and height, and its two in-plane axes (unit).
    half: [f32; 2],
    axes: [Vec3; 2],
}

impl PortalLink {
    /// The region on the other side from `from`.
    fn beyond(&self, from: Region) -> Region {
        match from == self.front {
            true => self.back,
            false => self.front,
        }
    }

    /// Whether a point is inside the opening's rectangle, grown by `margin`, whatever its
    /// distance from the plane.
    fn within_opening(&self, point: Vec3, margin: f32) -> bool {
        let d = point - self.center;
        (0..2).all(|i| d.dot(self.axes[i]).abs() <= self.half[i] + margin)
    }
}

/// A uniform grid over the rooms' bounds, so a thing is tested against the few rooms near it
/// rather than every room in the scene. Dense over the rooms' extent (cells in one array, each
/// cell's rooms a run of another), so a lookup is arithmetic, and anything wholly outside that
/// extent -- the street, the sky, the next block -- has no rooms near it at once.
#[derive(Debug, Clone, Default)]
struct RoomGrid {
    origin: Vec3,
    cell: f32,
    dims: [i32; 3],
    /// Where each cell's rooms start in `rooms`, and one past the last cell's.
    starts: Vec<u32>,
    rooms: Vec<u32>,
    /// The extent the grid covers.
    extent: Option<Aabb>,
}

/// Cells along each axis at most, so a city's worth of rooms spread wide is still a small grid.
const GRID_CELLS: f32 = 48.0;

impl RoomGrid {
    fn new(rooms: &[RoomBox]) -> Self {
        let Some(extent) = rooms.iter().map(|r| r.bounds).reduce(|a, b| union(&a, &b)) else {
            return Self::default();
        };
        // About a room a cell -- the rooms' mean largest extent, never under two metres -- and
        // no more than `GRID_CELLS` along the longest side.
        let mean = rooms
            .iter()
            .map(|r| (r.bounds.max - r.bounds.min).max_element())
            .sum::<f32>()
            / rooms.len() as f32;
        let size = extent.max - extent.min;
        let cell = mean.max(2.0).max(size.max_element() / GRID_CELLS);
        let dims = [0, 1, 2].map(|i| ((size[i] / cell).floor() as i32 + 1).max(1));
        let mut grid = Self {
            origin: extent.min,
            cell,
            dims,
            starts: Vec::new(),
            rooms: Vec::new(),
            extent: Some(extent),
        };
        let count = (dims[0] * dims[1] * dims[2]) as usize;
        let spans: Vec<([i32; 3], [i32; 3])> = rooms.iter().map(|r| grid.span(&r.bounds)).collect();
        let mut starts = vec![0u32; count + 1];
        for (low, high) in &spans {
            grid.each(*low, *high, |at| starts[at] += 1);
        }
        let mut total = 0u32;
        for slot in starts.iter_mut() {
            let here = *slot;
            *slot = total;
            total += here;
        }
        let mut filled = starts.clone();
        let mut members = vec![0u32; total as usize];
        for (index, (low, high)) in spans.iter().enumerate() {
            grid.each(*low, *high, |at| {
                members[filled[at] as usize] = index as u32;
                filled[at] += 1;
            });
        }
        grid.starts = starts;
        grid.rooms = members;
        grid
    }

    /// The cells a box covers, clamped to the grid.
    fn span(&self, aabb: &Aabb) -> ([i32; 3], [i32; 3]) {
        let at = |p: Vec3| {
            let c = ((p - self.origin) / self.cell).floor();
            [0, 1, 2].map(|i| (c[i] as i32).clamp(0, self.dims[i] - 1))
        };
        (at(aabb.min), at(aabb.max))
    }

    fn each(&self, low: [i32; 3], high: [i32; 3], mut f: impl FnMut(usize)) {
        for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    f(((x * self.dims[1] + y) * self.dims[2] + z) as usize);
                }
            }
        }
    }

    /// The rooms whose bounds may overlap `aabb`, each once, in index order.
    fn near(&self, aabb: &Aabb, room_count: usize, out: &mut Vec<u32>) {
        out.clear();
        let Some(extent) = &self.extent else {
            return;
        };
        if !overlaps(extent, aabb) {
            return;
        }
        let (low, high) = self.span(aabb);
        let cells = (0..3)
            .map(|i| i64::from(high[i] - low[i]) + 1)
            .product::<i64>();
        // Something larger than the building: every room is near it.
        if cells > room_count as i64 {
            out.extend(0..room_count as u32);
            return;
        }
        self.each(low, high, |at| {
            let (from, to) = (self.starts[at] as usize, self.starts[at + 1] as usize);
            out.extend_from_slice(&self.rooms[from..to]);
        });
        if cells > 1 {
            out.sort_unstable();
            out.dedup();
        }
    }
}

/// How a sound reaches a listener through the rooms: [`RoomGraph::sound_route`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SoundRoute {
    /// Listener and source are in the same room, or both outside.
    Direct,
    /// Through open portals: heard from the first portal's centre, `length` metres away all
    /// told.
    Through { portal: Vec3, length: f32 },
    /// Every way between them is shut.
    Shut,
}

/// The rooms and portals of a scene, placed, with which regions each portal joins.
#[derive(Debug, Clone, Default)]
pub struct RoomGraph {
    pub rooms: Vec<RoomBox>,
    pub portals: Vec<PortalLink>,
    /// The portals of each room, and last the outside's.
    adjacency: Vec<Vec<u32>>,
    grid: RoomGrid,
    /// Every portal the graph was made from, joined or not, and for each joined one its index
    /// among them: what a cached graph is compared with and takes its open flags from.
    quads: Vec<PortalQuad>,
    joined: Vec<u32>,
    /// Which joining of rooms this is: a new one for every graph made, so what was worked out
    /// against an older one ([`Memberships`]) is not trusted.
    generation: u64,
}

impl RoomGraph {
    /// Joins portals to the rooms either side of them.
    pub fn new(rooms: Vec<RoomBox>, portals: Vec<PortalQuad>) -> Self {
        let grid = RoomGrid::new(&rooms);
        let mut graph = Self {
            rooms,
            portals: Vec::new(),
            adjacency: Vec::new(),
            grid,
            quads: Vec::new(),
            joined: Vec::new(),
            generation: {
                static GENERATIONS: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(1);
                GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            },
        };
        let mut links = Vec::new();
        for (index, quad) in portals.iter().enumerate() {
            if let Some(link) = graph.link(*quad) {
                links.push(link);
                graph.joined.push(index as u32);
            }
        }
        graph.quads = portals;
        graph.adjacency = vec![Vec::new(); graph.rooms.len() + 1];
        for (index, link) in links.iter().enumerate() {
            for region in [link.front, link.back] {
                let slot = graph.slot(region);
                graph.adjacency[slot].push(index as u32);
            }
        }
        graph.portals = links;
        graph
    }

    /// The rooms and portals of a world, where their entities are this frame. `None` where the
    /// world has no rooms.
    pub fn from_world(world: &World) -> Option<Self> {
        let alpha = world
            .resource::<ackee_core::FixedTime>()
            .map_or(1.0, ackee_core::FixedTime::alpha);
        Self::from_world_at(world, alpha)
    }

    /// [`RoomGraph::from_world`] with the entities where they are `alpha` of the way from the
    /// last tick to this one: 1 for where the simulation has them, which is what a fixed tick
    /// asks for (Phase 40b's sound paths), so its answer does not depend on the frame rate.
    pub fn from_world_at(world: &World, alpha: f32) -> Option<Self> {
        let rooms: Vec<RoomBox> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &Room,
            )>()
            .map(|(e, t, g, i, room)| {
                let placed =
                    render_transform(t, g, i, alpha).matrix() * Mat4::from_translation(room.offset);
                RoomBox::new(Some(e), placed, room.half_extents)
            })
            .collect();
        if rooms.is_empty() {
            return None;
        }
        let portals: Vec<PortalQuad> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &Portal,
            )>()
            .map(|(e, t, g, i, portal)| {
                let placed = render_transform(t, g, i, alpha).matrix();
                PortalQuad::new(Some(e), placed, portal.size, portal.open)
            })
            .collect();
        Some(Self::new(rooms, portals))
    }

    /// The same, reusing `cache` where the rooms and the portals' openings have not moved
    /// since it was made -- only whether each portal is open is read again -- and replacing it
    /// where they have. A frame then pays for reading the boxes, not for joining the portals.
    pub fn from_world_cached<'a>(world: &World, cache: &'a mut Option<Self>) -> Option<&'a Self> {
        let alpha = world
            .resource::<ackee_core::FixedTime>()
            .map_or(1.0, ackee_core::FixedTime::alpha);
        let rooms: Vec<RoomBox> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &Room,
            )>()
            .map(|(e, t, g, i, room)| {
                let placed =
                    render_transform(t, g, i, alpha).matrix() * Mat4::from_translation(room.offset);
                RoomBox::new(Some(e), placed, room.half_extents)
            })
            .collect();
        if rooms.is_empty() {
            *cache = None;
            return None;
        }
        let portals: Vec<PortalQuad> = world
            .query_ref::<(
                Entity,
                &Transform,
                Option<&GlobalTransform>,
                Option<&Interpolated>,
                &Portal,
            )>()
            .map(|(e, t, g, i, portal)| {
                let placed = render_transform(t, g, i, alpha).matrix();
                PortalQuad::new(Some(e), placed, portal.size, portal.open)
            })
            .collect();
        let same = cache.as_ref().is_some_and(|graph| {
            graph.rooms == rooms
                && graph.quads.len() == portals.len()
                && graph
                    .quads
                    .iter()
                    .zip(&portals)
                    .all(|(a, b)| a.entity == b.entity && a.corners == b.corners)
        });
        match (same, cache.as_mut()) {
            (true, Some(graph)) => {
                for (link, &quad) in graph.portals.iter_mut().zip(&graph.joined) {
                    link.quad.open = portals[quad as usize].open;
                }
                graph.quads = portals;
            }
            _ => *cache = Some(Self::new(rooms, portals)),
        }
        cache.as_ref()
    }

    fn slot(&self, region: Region) -> usize {
        match region {
            OUTSIDE => self.rooms.len(),
            room => room,
        }
    }

    /// Which rooms a box reaches into (grown by the margin), and whether it reaches out of
    /// every room: [`RoomVisit::keeps`] with the reached rooms left to be asked later.
    fn membership(&self, bounds: &Aabb) -> (Vec<u32>, bool) {
        let mut near = Vec::with_capacity(8);
        self.grid.near(bounds, self.rooms.len(), &mut near);
        if near.is_empty() {
            return (Vec::new(), true);
        }
        let grown = grown(bounds, INSIDE_MARGIN);
        let inside: Vec<u32> = near
            .iter()
            .copied()
            .filter(|&i| self.rooms[i as usize].intersects(&grown))
            .collect();
        let outside = !corners(bounds).iter().all(|&corner| {
            near.iter()
                .any(|&i| self.rooms[i as usize].contains(corner, INSIDE_MARGIN))
        });
        (inside, outside)
    }

    /// The smallest room containing a point, or the outside.
    pub fn region_at(&self, point: Vec3) -> Region {
        let probe = Aabb {
            min: point,
            max: point,
        };
        let mut near = Vec::with_capacity(8);
        self.grid.near(&probe, self.rooms.len(), &mut near);
        near.iter()
            .map(|&i| i as usize)
            .filter(|&i| self.rooms[i].contains(point, 0.0))
            .min_by(|&a, &b| self.rooms[a].volume().total_cmp(&self.rooms[b].volume()))
            .unwrap_or(OUTSIDE)
    }

    /// A portal joined to the regions either side; `None` for one with no opening, or with the
    /// same region on both sides (a portal inside a room, or out in the open).
    fn link(&self, quad: PortalQuad) -> Option<PortalLink> {
        let normal = quad.normal();
        if normal == Vec3::ZERO {
            return None;
        }
        let center = quad.center();
        let side = |sign: f32| {
            SIDE_PROBES
                .iter()
                .map(|&d| self.region_at(center + normal * (sign * d)))
                .find(|&r| r != OUTSIDE)
                .unwrap_or(OUTSIDE)
        };
        let (front, back) = (side(1.0), side(-1.0));
        if front == back {
            return None;
        }
        let x = quad.corners[1] - quad.corners[0];
        let y = quad.corners[3] - quad.corners[0];
        Some(PortalLink {
            quad,
            center,
            normal,
            front,
            back,
            half: [x.length() * 0.5, y.length() * 0.5],
            axes: [x.normalize_or_zero(), y.normalize_or_zero()],
        })
    }

    /// How a sound at `to` reaches a listener at `from` through the rooms (Phase 40b): at once
    /// when both are in the same region, through the open portals by the shortest way when
    /// they are not, or not at all when every way is shut.
    ///
    /// The way is the shortest chain of open portals, measured centre to centre from the
    /// listener to the source; the sound is heard from the first portal on it, as far away as
    /// the whole way is long. Ties go to the portal listed first, so the answer is the same on
    /// every run.
    pub fn sound_route(&self, from: Vec3, to: Vec3) -> SoundRoute {
        let (start, goal) = (self.region_at(from), self.region_at(to));
        if start == goal {
            return SoundRoute::Direct;
        }
        let n = self.portals.len();
        // Dijkstra over portals: the best length to each, and the portal before it.
        let mut best = vec![f32::INFINITY; n];
        let mut first = vec![usize::MAX; n];
        let mut done = vec![false; n];
        for &index in &self.adjacency[self.slot(start)] {
            let index = index as usize;
            let link = &self.portals[index];
            if link.quad.open {
                best[index] = from.distance(link.center);
                first[index] = index;
            }
        }
        let mut result: Option<(f32, usize)> = None;
        loop {
            let Some(at) = (0..n)
                .filter(|&i| !done[i] && best[i].is_finite())
                .min_by(|&a, &b| best[a].total_cmp(&best[b]).then(a.cmp(&b)))
            else {
                break;
            };
            done[at] = true;
            let link = self.portals[at];
            if result.is_some_and(|(length, _)| best[at] >= length) {
                break;
            }
            for region in [link.front, link.back] {
                if region == goal {
                    let length = best[at] + link.center.distance(to);
                    if result.is_none_or(|(l, _)| length < l) {
                        result = Some((length, first[at]));
                    }
                }
                for &next in &self.adjacency[self.slot(region)] {
                    let next = next as usize;
                    let other = &self.portals[next];
                    if done[next] || !other.quad.open {
                        continue;
                    }
                    let length = best[at] + link.center.distance(other.center);
                    if length < best[next] {
                        best[next] = length;
                        first[next] = first[at];
                    }
                }
            }
        }
        match result {
            Some((length, portal)) => SoundRoute::Through {
                portal: self.portals[portal].center,
                length,
            },
            None => SoundRoute::Shut,
        }
    }

    /// Where the walk starts from an eye: the room it is in, or -- in no room -- both sides of
    /// a portal it stands in (a doorway's depth, between two rooms' walls), or else the outside.
    fn starts(&self, eye: Vec3) -> Vec<Region> {
        let region = self.region_at(eye);
        if region != OUTSIDE {
            return vec![region];
        }
        let reach = SIDE_PROBES[SIDE_PROBES.len() - 1];
        let mut starts = Vec::new();
        for link in &self.portals {
            let s = (eye - link.center).dot(link.normal);
            if s.abs() <= reach && link.within_opening(eye, DOORWAY) {
                for region in [link.back, link.front] {
                    if !starts.contains(&region) {
                        starts.push(region);
                    }
                }
            }
        }
        if starts.is_empty() {
            starts.push(OUTSIDE);
        }
        starts
    }

    /// Walks the rooms a view can see: from the eye's region out through every open portal
    /// in its frustum, narrowing the frustum to each portal's opening.
    pub fn visit(&self, view: &RoomView) -> RoomVisit {
        self.visit_within(view, MAX_PORTAL_STEPS)
    }

    /// The same, giving up after `budget` crossings.
    fn visit_within(&self, view: &RoomView, budget: u32) -> RoomVisit {
        let mut visit = RoomVisit {
            active: true,
            reached: vec![false; self.rooms.len()],
            outside: false,
            camera: OUTSIDE,
            portals: vec![false; self.portals.len()],
            steps: 0,
            gave_up: false,
            culled: RoomCounts::default(),
        };
        let starts = self.starts(view.eye);
        visit.camera = starts[0];
        let frustum = Cone::of(&view.view_proj);
        let walk = Walk {
            view,
            far: frustum.planes[5],
            budget,
        };
        let mut path = Vec::new();
        for &start in &starts {
            self.walk(&walk, start, &frustum, &mut path, &mut visit);
        }
        if visit.gave_up {
            visit.reached.iter_mut().for_each(|r| *r = true);
            visit.outside = true;
        }
        visit
    }

    fn walk(
        &self,
        walk: &Walk,
        region: Region,
        cone: &Cone,
        path: &mut Vec<u32>,
        visit: &mut RoomVisit,
    ) {
        let (view, far) = (walk.view, walk.far);
        match region {
            OUTSIDE => visit.outside = true,
            room => visit.reached[room] = true,
        }
        if path.len() >= MAX_PORTAL_DEPTH || visit.gave_up {
            return;
        }
        for &index in &self.adjacency[self.slot(region)] {
            let link = &self.portals[index as usize];
            if !link.quad.open || path.contains(&index) {
                continue;
            }
            // Which side of the portal the eye is on, positive in front.
            let s = (view.eye - link.center).dot(link.normal);
            let facing = match region == link.front {
                true => s,
                false => -s,
            };
            let beyond = link.beyond(region);
            let next = if facing.abs() <= DOORWAY && link.within_opening(view.eye, DOORWAY) {
                // Standing in the doorway: it sees both ways with what it has.
                Some(cone.clone())
            } else if facing <= 1e-4 {
                // Seen from behind, or edge on from outside its opening: nothing through it.
                None
            } else {
                cone.narrowed(view.eye, &link.quad.corners, link.center, link.normal, far)
            };
            let Some(next) = next else {
                continue;
            };
            visit.steps += 1;
            if visit.steps > walk.budget {
                visit.gave_up = true;
                return;
            }
            visit.portals[index as usize] = true;
            path.push(index);
            self.walk(walk, beyond, &next, path, visit);
            path.pop();
        }
    }
}

/// What stays the same through one walk: the view, its far plane and how many crossings it
/// may make.
struct Walk<'a> {
    view: &'a RoomView,
    far: Vec4,
    budget: u32,
}

/// What the walk is taken from: the eye and its view-projection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomView {
    pub eye: Vec3,
    pub view_proj: Mat4,
}

/// A frustum as planes facing inward, each `dot(xyz, p) + w >= 0` inside and normalized.
#[derive(Debug, Clone)]
struct Cone {
    planes: Vec<Vec4>,
}

impl Cone {
    fn of(view_proj: &Mat4) -> Self {
        Self {
            planes: Frustum::new(view_proj)
                .planes()
                .iter()
                .map(|p| {
                    let length = p.truncate().length();
                    if length > 0.0 { *p / length } else { *p }
                })
                .collect(),
        }
    }

    /// The part of this frustum seen through a portal's opening: its edges' planes through the
    /// eye, the portal's own plane (nothing nearer than the opening is beyond it) and the far
    /// plane. `None` where no part of the opening is inside.
    fn narrowed(
        &self,
        eye: Vec3,
        corners: &[Vec3; 4],
        center: Vec3,
        normal: Vec3,
        far: Vec4,
    ) -> Option<Self> {
        let mut polygon: Vec<Vec3> = corners.to_vec();
        for plane in &self.planes {
            polygon = clip(&polygon, *plane);
            if polygon.len() < 3 {
                return None;
            }
        }
        let centroid = polygon.iter().copied().sum::<Vec3>() / polygon.len() as f32;
        let mut planes = Vec::with_capacity(polygon.len() + 2);
        for i in 0..polygon.len() {
            let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
            let n = (a - eye).cross(b - eye);
            let length = n.length();
            if length < 1e-8 {
                continue;
            }
            let mut n = n / length;
            if n.dot(centroid - eye) < 0.0 {
                n = -n;
            }
            planes.push(n.extend(-n.dot(eye) + NARROW_MARGIN));
        }
        if planes.len() < 3 {
            return None;
        }
        // The portal's plane, facing away from the eye.
        let away = match normal.dot(center - eye) >= 0.0 {
            true => normal,
            false => -normal,
        };
        planes.push(away.extend(-away.dot(center) + NARROW_MARGIN));
        planes.push(far);
        Some(Self { planes })
    }
}

/// A convex polygon clipped to the inside of a plane (Sutherland--Hodgman).
fn clip(polygon: &[Vec3], plane: Vec4) -> Vec<Vec3> {
    let distance = |p: Vec3| plane.truncate().dot(p) + plane.w;
    let mut out = Vec::with_capacity(polygon.len() + 1);
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
        let (da, db) = (distance(a), distance(b));
        if da >= 0.0 {
            out.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let t = da / (da - db);
            out.push(a + (b - a) * t);
        }
    }
    out
}

/// What a frame's culling left out, by kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoomCounts {
    /// Meshes out of the frame's views but kept for the sun's, the ray scene and the clipmap.
    pub meshes: u32,
    /// Skinned models, virtual models, sprites, hair and cloth left out.
    pub models: u32,
    /// Point, spot and area lights left out.
    pub lights: u32,
    /// Particle emitters left out.
    pub emitters: u32,
    /// Decals, fog volumes and reflection probes left out.
    pub volumes: u32,
}

/// The rooms a view reached, and the test the extraction asks of everything it reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomVisit {
    /// Whether culling ran at all. An inactive visit keeps everything.
    pub active: bool,
    /// For each room of the graph, whether the walk reached it.
    pub reached: Vec<bool>,
    /// Whether the walk reached the outside.
    pub outside: bool,
    /// The region the eye is in.
    pub camera: Region,
    /// For each portal, whether the walk went through it.
    pub portals: Vec<bool>,
    /// Portal crossings the walk made.
    pub steps: u32,
    /// Whether the walk ran out of crossings and so reached everything.
    pub gave_up: bool,
    /// What the extraction left out with it.
    pub culled: RoomCounts,
}

impl RoomVisit {
    /// A visit that keeps everything: no rooms, or culling off.
    pub fn inactive() -> Self {
        Self {
            camera: OUTSIDE,
            ..Self::default()
        }
    }

    /// Whether something with these world bounds stays in the frame: it reaches into a room
    /// the walk reached, or out of every room (the outside is always drawn). Only what lies
    /// wholly inside rooms the walk did not reach is left out.
    pub fn keeps(&self, graph: &RoomGraph, bounds: &Aabb) -> bool {
        if !self.active {
            return true;
        }
        thread_local! {
            static NEAR: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        NEAR.with_borrow_mut(|near| {
            graph.grid.near(bounds, graph.rooms.len(), near);
            if near.is_empty() {
                return true;
            }
            let rooms = &graph.rooms;
            if near.iter().any(|&i| {
                let room = &rooms[i as usize];
                self.reached[i as usize] && room.intersects(&grown(bounds, INSIDE_MARGIN))
            }) {
                return true;
            }
            // Wholly inside unreached rooms, or reaching out of them into the outside?
            !corners(bounds).iter().all(|&corner| {
                near.iter()
                    .any(|&i| rooms[i as usize].contains(corner, INSIDE_MARGIN))
            })
        })
    }

    /// The same test for an entity, through what `members` remembers of where it stands:
    /// which rooms its bounds reach into and whether they reach out of every room. Worked out
    /// once and kept while the entity's matrix, its `mesh` (any number that changes with what
    /// its bounds are made of) and the rooms stay as they were, so a building's furniture costs
    /// a lookup a frame rather than a test against the rooms.
    pub fn keeps_entity(
        &self,
        graph: &RoomGraph,
        members: &mut Memberships,
        entity: Entity,
        model: &Mat4,
        mesh: u64,
        bounds: impl FnOnce() -> Option<Aabb>,
    ) -> bool {
        if !self.active {
            return true;
        }
        self.begin_members(graph, members);
        let (keeps, found) = self.look_up(graph, members, entity, model, mesh, bounds);
        members.remember(entity, found);
        keeps
    }

    /// [`RoomVisit::keeps_entity`] in two halves, so that many entities can be looked up at
    /// once (extraction's walk over the meshes on the worker pool, Phase 23): this first, on
    /// the thread that owns `members`, before any [`RoomVisit::look_up`] of the frame.
    pub fn begin_members(&self, graph: &RoomGraph, members: &mut Memberships) {
        if self.active && members.generation != graph.generation {
            members.entries.clear();
            members.generation = graph.generation;
        }
    }

    /// Whether the entity stays, from what `members` remembers where that still holds and
    /// from the rooms where it does not, without writing anything: the second half is
    /// [`Memberships::remember`], which takes what this found.
    pub fn look_up(
        &self,
        graph: &RoomGraph,
        members: &Memberships,
        entity: Entity,
        model: &Mat4,
        mesh: u64,
        bounds: impl FnOnce() -> Option<Aabb>,
    ) -> (bool, Found) {
        if !self.active {
            return (true, Found::Nothing);
        }
        let (rooms, outside) = match members.entries.get(&entity) {
            Some(member) if member.model == *model && member.mesh == mesh => {
                let keeps =
                    member.outside || member.rooms.iter().any(|&room| self.reached[room as usize]);
                return (keeps, Found::Remembered);
            }
            _ => match bounds() {
                Some(bounds) => graph.membership(&bounds),
                None => return (true, Found::Nothing),
            },
        };
        let keeps = outside || rooms.iter().any(|&room| self.reached[room as usize]);
        let member = Member {
            model: *model,
            mesh,
            rooms,
            outside,
            seen: members.frame,
        };
        (keeps, Found::New(Box::new(member)))
    }

    /// The rooms the walk reached, by entity.
    pub fn reached_rooms(&self, graph: &RoomGraph) -> Vec<Entity> {
        graph
            .rooms
            .iter()
            .zip(&self.reached)
            .filter(|(_, reached)| **reached)
            .filter_map(|(room, _)| room.entity)
            .collect()
    }
}

pub(crate) fn grown(aabb: &Aabb, by: f32) -> Aabb {
    Aabb {
        min: aabb.min - Vec3::splat(by),
        max: aabb.max + Vec3::splat(by),
    }
}

/// Two boxes' bounds.
pub(crate) fn union(a: &Aabb, b: &Aabb) -> Aabb {
    Aabb {
        min: a.min.min(b.min),
        max: a.max.max(b.max),
    }
}

/// Where an emitter's live particles are, grown by the largest a particle is drawn.
pub(crate) fn particle_bounds(emitter: &crate::ParticleEmitter) -> Aabb {
    let size = emitter.desc.size[0].abs().max(emitter.desc.size[1].abs());
    let bounds = Aabb::from_points(
        emitter
            .particles
            .iter()
            .map(|particle| emitter.position_of(particle).to_array()),
    );
    grown(&bounds, size)
}

/// A model's world bounds: its mesh's box carried by its matrix.
pub(crate) fn world_bounds(model: &Mat4, local: &Aabb) -> Aabb {
    let center = model.transform_point3((local.min + local.max) * 0.5);
    let half = (local.max - local.min) * 0.5;
    let axes = [model.x_axis, model.y_axis, model.z_axis].map(|a| a.truncate().abs());
    let extent = axes[0] * half.x + axes[1] * half.y + axes[2] * half.z;
    Aabb {
        min: center - extent,
        max: center + extent,
    }
}

/// What a light reaches: a sphere of `reach`, or for a spot light of `outer` half-angle
/// pointing along `direction`, the part of that sphere inside its cone -- the apex, and the
/// cap the cone cuts from the sphere.
pub(crate) fn light_bounds(
    position: Vec3,
    direction: Vec3,
    reach: f32,
    outer: Option<f32>,
) -> Aabb {
    let Some(outer) = outer.filter(|outer| *outer < std::f32::consts::FRAC_PI_2 - 1e-3) else {
        return sphere_bounds(position, reach);
    };
    let axis = direction.normalize_or(Vec3::NEG_Z);
    let (sin, cos) = outer.sin_cos();
    // The rim: a circle `reach * cos` along the axis, of radius `reach * sin`.
    let centre = position + axis * (reach * cos);
    let across = Vec3::new(
        (1.0 - axis.x * axis.x).max(0.0).sqrt(),
        (1.0 - axis.y * axis.y).max(0.0).sqrt(),
        (1.0 - axis.z * axis.z).max(0.0).sqrt(),
    ) * (reach * sin);
    let tip = position + axis * reach;
    Aabb {
        min: position.min(centre - across).min(tip),
        max: position.max(centre + across).max(tip),
    }
}

/// A sphere's bounds.
pub(crate) fn sphere_bounds(center: Vec3, radius: f32) -> Aabb {
    Aabb {
        min: center - Vec3::splat(radius),
        max: center + Vec3::splat(radius),
    }
}

/// Where each still thing stands among the rooms, kept from frame to frame
/// ([`RoomVisit::keeps_entity`]).
#[derive(Debug, Default)]
pub struct Memberships {
    entries: std::collections::HashMap<Entity, Member, EntityHashing>,
    generation: u64,
    frame: u64,
}

impl Memberships {
    /// Writes back what [`RoomVisit::look_up`] found for `entity`: that it was seen this
    /// frame, and where it stands if that was worked out anew.
    pub fn remember(&mut self, entity: Entity, found: Found) {
        match found {
            Found::Nothing => {}
            Found::Remembered => {
                if let Some(member) = self.entries.get_mut(&entity) {
                    member.seen = self.frame;
                }
            }
            Found::New(member) => {
                self.entries.insert(entity, *member);
            }
        }
    }

    /// Starts a frame: what is not seen in this one and the next few is forgotten.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        if self.frame.is_multiple_of(64) {
            let frame = self.frame;
            self.entries.retain(|_, member| frame - member.seen < 64);
        }
    }

    /// Entities remembered.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether none is.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// What [`RoomVisit::look_up`] found of an entity, for [`Memberships::remember`].
#[derive(Debug)]
pub enum Found {
    /// Nothing to remember: culling is off, or the entity has no bounds.
    Nothing,
    /// What was remembered still holds.
    Remembered,
    /// Where it stands, worked out anew.
    New(Box<Member>),
}

/// Where an entity stands among the rooms, as [`Memberships`] remember it.
#[derive(Debug)]
pub struct Member {
    model: Mat4,
    mesh: u64,
    rooms: Vec<u32>,
    outside: bool,
    seen: u64,
}

/// A hash for entities, which are already well-spread numbers: one multiply rather than SipHash.
type EntityHashing = std::hash::BuildHasherDefault<EntityHasher>;

#[derive(Debug, Default)]
struct EntityHasher(u64);

impl std::hash::Hasher for EntityHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// The last frame's culling, as a game, an editor or a test reads it
/// ([`crate::Renderer::room_report`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomReport {
    /// Whether culling ran: the scene has rooms, the camera has perspective and culling is on.
    pub active: bool,
    /// The room the camera is in; `None` outside every room.
    pub camera_room: Option<Entity>,
    /// Rooms in the scene, and the ones the walk reached.
    pub rooms: u32,
    pub reached: Vec<Entity>,
    /// Whether the walk reached the outside.
    pub outside: bool,
    /// Portals in the scene (those joining two regions), and the ones the walk went through.
    pub portals: u32,
    pub portals_crossed: Vec<Entity>,
    /// Whether the walk ran out of crossings, and so culled nothing.
    pub gave_up: bool,
    /// What was left out of the frame.
    pub culled: RoomCounts,
}

impl RoomReport {
    pub(crate) fn new(graph: Option<&RoomGraph>, visit: &RoomVisit) -> Self {
        let Some(graph) = graph.filter(|_| visit.active) else {
            return Self {
                rooms: graph.map_or(0, |g| g.rooms.len() as u32),
                portals: graph.map_or(0, |g| g.portals.len() as u32),
                ..Self::default()
            };
        };
        Self {
            active: true,
            camera_room: match visit.camera {
                OUTSIDE => None,
                room => graph.rooms[room].entity,
            },
            rooms: graph.rooms.len() as u32,
            reached: visit.reached_rooms(graph),
            outside: visit.outside,
            portals: graph.portals.len() as u32,
            portals_crossed: graph
                .portals
                .iter()
                .zip(&visit.portals)
                .filter(|(_, crossed)| **crossed)
                .filter_map(|(link, _)| link.quad.entity)
                .collect(),
            gave_up: visit.gave_up,
            culled: visit.culled,
        }
    }
}

/// The debug view of a world's rooms and portals: each room's box, green where the last frame
/// reached it and grey where it was culled, and each portal's opening, cyan where the walk
/// went through it, blue open and red shut.
pub fn debug_lines(world: &World, report: &RoomReport) -> Vec<crate::DebugLine> {
    let Some(graph) = RoomGraph::from_world(world) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    let line = |from: Vec3, to: Vec3, color: [f32; 4]| crate::DebugLine {
        from,
        to,
        color,
        on_top: false,
    };
    for room in &graph.rooms {
        let reached = !report.active || room.entity.is_some_and(|e| report.reached.contains(&e));
        let color = match reached {
            true => [0.25, 0.9, 0.35, 1.0],
            false => [0.45, 0.45, 0.45, 0.6],
        };
        let corner = |x: f32, y: f32, z: f32| {
            room.center
                + room.axes[0] * (x * room.half.x)
                + room.axes[1] * (y * room.half.y)
                + room.axes[2] * (z * room.half.z)
        };
        for (a, b) in BOX_EDGES {
            lines.push(line(
                corner(a[0], a[1], a[2]),
                corner(b[0], b[1], b[2]),
                color,
            ));
        }
    }
    for link in &graph.portals {
        let crossed = link
            .quad
            .entity
            .is_some_and(|e| report.portals_crossed.contains(&e));
        let color = match (crossed, link.quad.open) {
            (true, _) => [0.2, 0.95, 1.0, 1.0],
            (false, true) => [0.3, 0.5, 1.0, 1.0],
            (false, false) => [1.0, 0.25, 0.2, 1.0],
        };
        let c = link.quad.corners;
        for i in 0..4 {
            lines.push(line(c[i], c[(i + 1) % 4], color));
        }
        if !link.quad.open {
            lines.push(line(c[0], c[2], color));
            lines.push(line(c[1], c[3], color));
        }
        // Which way it faces: a short tick from its centre.
        lines.push(line(link.center, link.center + link.normal * 0.3, color));
    }
    lines
}

const BOX_EDGES: [([f32; 3], [f32; 3]); 12] = [
    ([-1.0, -1.0, -1.0], [1.0, -1.0, -1.0]),
    ([-1.0, 1.0, -1.0], [1.0, 1.0, -1.0]),
    ([-1.0, -1.0, 1.0], [1.0, -1.0, 1.0]),
    ([-1.0, 1.0, 1.0], [1.0, 1.0, 1.0]),
    ([-1.0, -1.0, -1.0], [-1.0, 1.0, -1.0]),
    ([1.0, -1.0, -1.0], [1.0, 1.0, -1.0]),
    ([-1.0, -1.0, 1.0], [-1.0, 1.0, 1.0]),
    ([1.0, -1.0, 1.0], [1.0, 1.0, 1.0]),
    ([-1.0, -1.0, -1.0], [-1.0, -1.0, 1.0]),
    ([1.0, -1.0, -1.0], [1.0, -1.0, 1.0]),
    ([-1.0, 1.0, -1.0], [-1.0, 1.0, 1.0]),
    ([1.0, 1.0, -1.0], [1.0, 1.0, 1.0]),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// A perspective view from `eye` towards `target`, 90 degrees wide, square.
    fn view(eye: Vec3, target: Vec3) -> RoomView {
        let view = Transform::from_translation(eye)
            .looking_at(target, Vec3::Y)
            .matrix()
            .inverse();
        let proj = ackee_core::math::camera::rh::proj::directx::perspective(
            std::f32::consts::FRAC_PI_2,
            1.0,
            0.1,
            200.0,
        );
        RoomView {
            eye,
            view_proj: proj * view,
        }
    }

    /// A door in the wall between two rooms along X, at `x`, facing +X.
    fn door(x: f32, z: f32, open: bool) -> PortalQuad {
        let transform = Mat4::from_translation(Vec3::new(x, 1.0, z))
            * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        PortalQuad::new(None, transform, [1.0, 2.0], open)
    }

    /// Rooms 4 m wide along X with 0.2 m walls between them, 3 m high, each with a door in
    /// the wall on its +X side, the last one's opening onto the outside.
    fn corridor(count: usize, open: &[bool]) -> RoomGraph {
        let rooms = (0..count)
            .map(|i| {
                RoomBox::aligned(
                    None,
                    Vec3::new(i as f32 * 4.2, 1.5, 0.0),
                    Vec3::new(2.0, 1.5, 2.0),
                )
            })
            .collect();
        let portals = (0..count)
            .map(|i| {
                door(
                    i as f32 * 4.2 + 2.1,
                    0.0,
                    open.get(i).copied().unwrap_or(true),
                )
            })
            .collect();
        RoomGraph::new(rooms, portals)
    }

    fn bounds_at(center: Vec3, half: f32) -> Aabb {
        sphere_bounds(center, half)
    }

    #[test]
    fn a_sound_in_another_room_is_heard_through_the_nearest_open_portal() {
        let graph = corridor(3, &[]);
        let listener = Vec3::new(0.0, 1.0, 1.0);
        assert_eq!(
            graph.sound_route(listener, Vec3::new(-1.0, 1.0, 0.0)),
            SoundRoute::Direct
        );
        let source = Vec3::new(8.4, 1.0, 0.0);
        let SoundRoute::Through { portal, length } = graph.sound_route(listener, source) else {
            panic!("the doors are open");
        };
        assert_eq!(
            portal,
            Vec3::new(2.1, 1.0, 0.0),
            "heard from the first door"
        );
        let expected = listener.distance(Vec3::new(2.1, 1.0, 0.0))
            + Vec3::new(2.1, 1.0, 0.0).distance(Vec3::new(6.3, 1.0, 0.0))
            + Vec3::new(6.3, 1.0, 0.0).distance(source);
        assert!(
            (length - expected).abs() < 1e-4,
            "{length} against {expected}"
        );
        // Shut the second door and the way is shut; the outside is the only other way, and the
        // third room's door to it is beyond the shut one.
        let shut = corridor(3, &[true, false, true]);
        assert_eq!(shut.sound_route(listener, source), SoundRoute::Shut);
    }

    #[test]
    fn of_two_ways_the_shorter_one_carries_the_sound() {
        // Two rooms side by side along X, joined by a near door and a far one.
        let rooms = vec![
            RoomBox::aligned(None, Vec3::new(0.0, 1.5, 0.0), Vec3::new(2.0, 1.5, 6.0)),
            RoomBox::aligned(None, Vec3::new(4.2, 1.5, 0.0), Vec3::new(2.0, 1.5, 6.0)),
        ];
        let portals = vec![door(2.1, 5.0, true), door(2.1, -5.0, true)];
        let graph = RoomGraph::new(rooms, portals);
        let route = graph.sound_route(Vec3::new(0.0, 1.0, -4.0), Vec3::new(4.0, 1.0, -4.0));
        assert!(
            matches!(route, SoundRoute::Through { portal, .. } if portal.z == -5.0),
            "{route:?}"
        );
    }

    #[test]
    fn portals_find_the_rooms_either_side_and_the_outside() {
        let graph = corridor(3, &[]);
        assert_eq!(graph.portals.len(), 3);
        assert_eq!((graph.portals[0].back, graph.portals[0].front), (0, 1));
        assert_eq!((graph.portals[1].back, graph.portals[1].front), (1, 2));
        assert_eq!(
            (graph.portals[2].back, graph.portals[2].front),
            (2, OUTSIDE)
        );
    }

    #[test]
    fn a_chain_of_open_rooms_is_seen_down_its_length() {
        let graph = corridor(4, &[]);
        // In the first room, looking down the doors' line.
        let visit = graph.visit(&view(Vec3::new(-1.5, 1.0, 0.0), Vec3::new(20.0, 1.0, 0.0)));
        assert_eq!(visit.camera, 0);
        assert_eq!(visit.reached, vec![true; 4]);
        assert!(visit.outside, "the last door opens onto the outside");
        // Looking the other way, at the first room's back wall: nothing but the room.
        let visit = graph.visit(&view(Vec3::new(1.5, 1.0, 0.0), Vec3::new(-20.0, 1.0, 0.0)));
        assert_eq!(visit.reached, vec![true, false, false, false]);
        assert!(!visit.outside);
    }

    #[test]
    fn a_closed_door_stops_the_walk_and_opening_it_brings_the_room_back() {
        let graph = corridor(3, &[true, false, true]);
        let eye = view(Vec3::new(-1.5, 1.0, 0.0), Vec3::new(20.0, 1.0, 0.0));
        let visit = graph.visit(&eye);
        assert_eq!(visit.reached, vec![true, true, false]);
        assert!(!visit.outside);
        // Something in the room behind the shut door is left out; the rooms seen are kept.
        let behind = bounds_at(Vec3::new(8.4, 1.0, 0.5), 0.4);
        assert!(!visit.keeps(&graph, &behind));
        assert!(visit.keeps(&graph, &bounds_at(Vec3::new(4.2, 1.0, 0.5), 0.4)));
        // The same frame the door opens, the room is back.
        let graph = corridor(3, &[true, true, true]);
        let visit = graph.visit(&eye);
        assert_eq!(visit.reached, vec![true; 3]);
        assert!(visit.keeps(&graph, &behind));
    }

    #[test]
    fn a_camera_outside_sees_in_through_the_windows_it_can_see() {
        let graph = corridor(3, &[]);
        // Outside, beyond the last door, looking back in through it.
        let visit = graph.visit(&view(Vec3::new(14.0, 1.0, 0.0), Vec3::new(-20.0, 1.0, 0.0)));
        assert_eq!(visit.camera, OUTSIDE);
        assert!(visit.outside);
        assert_eq!(visit.reached, vec![true; 3]);
        // Outside looking away from the building: no room, and the outside still drawn.
        let visit = graph.visit(&view(Vec3::new(14.0, 1.0, 0.0), Vec3::new(40.0, 1.0, 0.0)));
        assert_eq!(visit.reached, vec![false; 3]);
        let street = bounds_at(Vec3::new(20.0, 0.5, 0.0), 1.0);
        assert!(visit.keeps(&graph, &street));
        // Something in the building's middle room is out of the frame.
        assert!(!visit.keeps(&graph, &bounds_at(Vec3::new(4.2, 1.0, 1.0), 0.3)));
        // A thing reaching out of a room into the outside is always drawn.
        assert!(visit.keeps(&graph, &bounds_at(Vec3::new(4.2, 1.0, 2.0), 0.5)));
    }

    #[test]
    fn a_portal_edge_on_shows_nothing_and_standing_in_it_shows_both_ways() {
        // Two rooms that touch, with a door in the plane between them.
        let half = Vec3::new(2.0, 1.5, 2.0);
        let rooms = vec![
            RoomBox::aligned(None, Vec3::new(0.0, 1.5, 0.0), half),
            RoomBox::aligned(None, Vec3::new(4.0, 1.5, 0.0), half),
        ];
        let graph = RoomGraph::new(rooms, vec![door(2.0, 0.0, true)]);
        assert_eq!(graph.portals.len(), 1);
        // In room 0, level with the door's plane but beside the opening, looking along the
        // wall past it: the opening is a line.
        let eye = Vec3::new(2.0 - 1e-5, 1.0, 1.5);
        let side = graph.visit(&view(eye, Vec3::new(2.0 - 1e-5, 1.0, -20.0)));
        assert_eq!(side.camera, 0);
        assert!(!side.reached[1], "an opening seen edge on shows nothing");
        // In the doorway itself, looking along the wall: both rooms.
        let doorway = graph.visit(&view(Vec3::new(2.0, 1.0, 0.0), Vec3::new(2.0, 1.0, -20.0)));
        assert!(doorway.reached[0] && doorway.reached[1]);
    }

    #[test]
    fn a_cycle_of_portals_ends() {
        // Four rooms in a ring around a solid core, each opening into the next: a loop.
        let half = Vec3::new(2.0, 1.5, 2.0);
        let rooms = vec![
            RoomBox::aligned(None, Vec3::new(0.0, 1.5, 0.0), half),
            RoomBox::aligned(None, Vec3::new(4.2, 1.5, 0.0), half),
            RoomBox::aligned(None, Vec3::new(4.2, 1.5, 4.2), half),
            RoomBox::aligned(None, Vec3::new(0.0, 1.5, 4.2), half),
        ];
        let along_z = |x: f32, z: f32| {
            PortalQuad::new(
                None,
                Mat4::from_translation(Vec3::new(x, 1.0, z)),
                [1.0, 2.0],
                true,
            )
        };
        let portals = vec![
            door(2.1, 0.0, true),
            along_z(4.2, 2.1),
            door(2.1, 4.2, true),
            along_z(0.0, 2.1),
        ];
        let graph = RoomGraph::new(rooms, portals);
        assert_eq!(graph.portals.len(), 4);
        for target in [Vec3::new(20.0, 1.0, 0.0), Vec3::new(0.0, 1.0, 20.0)] {
            let visit = graph.visit(&view(Vec3::new(-1.0, 1.0, -1.0), target));
            assert!(!visit.gave_up);
            assert!(visit.steps <= 16, "{} crossings", visit.steps);
            assert!(visit.reached[0]);
        }
    }

    #[test]
    fn a_walk_past_its_budget_reaches_everything() {
        // An open-plan floor: eight by eight rooms, every shared wall a portal as wide as the
        // wall, looked across diagonally. The narrowing keeps it to a couple of hundred
        // crossings; a budget of fifty is not enough.
        let n = 8;
        let half = Vec3::new(2.0, 1.5, 2.0);
        let rooms = (0..n * n)
            .map(|i| {
                let (x, z) = ((i % n) as f32 * 4.0, (i / n) as f32 * 4.0);
                RoomBox::aligned(None, Vec3::new(x, 1.5, z), half)
            })
            .collect();
        let mut portals = Vec::new();
        for i in 0..n {
            for j in 0..n {
                let (x, z) = (i as f32 * 4.0, j as f32 * 4.0);
                if i + 1 < n {
                    let at = Mat4::from_translation(Vec3::new(x + 2.0, 1.5, z))
                        * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
                    portals.push(PortalQuad::new(None, at, [3.9, 2.9], true));
                }
                if j + 1 < n {
                    let at = Mat4::from_translation(Vec3::new(x, 1.5, z + 2.0));
                    portals.push(PortalQuad::new(None, at, [3.9, 2.9], true));
                }
            }
        }
        let graph = RoomGraph::new(rooms, portals);
        let eye = view(Vec3::new(-1.5, 1.5, -1.5), Vec3::new(40.0, 1.5, 40.0));
        let whole = graph.visit(&eye);
        assert!(
            !whole.gave_up && whole.steps < 400,
            "{} crossings",
            whole.steps
        );
        let visit = graph.visit_within(&eye, 50);
        assert!(visit.gave_up);
        assert!(
            visit.reached.iter().all(|&r| r),
            "giving up reaches every room"
        );
        assert!(visit.keeps(&graph, &bounds_at(Vec3::new(28.0, 1.0, 0.0), 0.3)));
    }

    #[test]
    fn a_walk_stops_at_its_depth_bound() {
        // A long line of rooms with doors both ways is still bounded by its depth.
        let graph = corridor(MAX_PORTAL_DEPTH + 8, &[]);
        let visit = graph.visit(&view(Vec3::new(-1.5, 1.0, 0.0), Vec3::new(400.0, 1.0, 0.0)));
        assert!(!visit.gave_up);
        assert!(visit.reached[MAX_PORTAL_DEPTH - 1]);
        assert!(!visit.reached[MAX_PORTAL_DEPTH + 7], "past the depth bound");
    }

    #[test]
    fn a_spot_light_reaches_its_cone_and_not_the_sphere_around_it() {
        let apex = Vec3::new(0.0, 3.0, 0.0);
        let cone = light_bounds(apex, Vec3::NEG_Y, 3.0, Some(0.6));
        assert!(
            (cone.min.y - 0.0).abs() < 1e-5,
            "down to the floor: {cone:?}"
        );
        assert!((cone.max.y - 3.0).abs() < 1e-5);
        let across = 3.0 * 0.6f32.sin();
        assert!((cone.max.x - across).abs() < 1e-4 && (cone.min.z + across).abs() < 1e-4);
        // A wide cone, or a point light, is the sphere.
        assert_eq!(
            light_bounds(apex, Vec3::NEG_Y, 3.0, None),
            sphere_bounds(apex, 3.0)
        );
        assert_eq!(
            light_bounds(apex, Vec3::NEG_Y, 3.0, Some(1.6)),
            sphere_bounds(apex, 3.0)
        );
    }

    #[test]
    fn a_turned_room_holds_what_is_inside_it() {
        let turned = Mat4::from_translation(Vec3::new(10.0, 1.5, 0.0))
            * Mat4::from_rotation_y(0.6)
            * Mat4::from_scale(Vec3::new(2.0, 1.0, 1.0));
        let room = RoomBox::new(None, turned, Vec3::new(1.0, 1.5, 2.0));
        assert!(room.contains(Vec3::new(10.0, 1.0, 0.0), 0.0));
        assert!((room.half.x - 2.0).abs() < 1e-5, "the scale scales it");
        assert!(!room.contains(Vec3::new(13.5, 1.0, 0.0), 0.0));
        assert!(room.intersects(&bounds_at(Vec3::new(11.0, 1.0, 1.0), 0.2)));
        assert!(!room.intersects(&bounds_at(Vec3::new(10.0, 5.0, 0.0), 0.2)));
    }

    #[test]
    fn a_camera_between_two_rooms_walls_sees_both() {
        let graph = corridor(3, &[]);
        // In the door's depth, in neither room's box.
        let eye = Vec3::new(2.1, 1.0, 0.0);
        assert_eq!(graph.region_at(eye), OUTSIDE);
        let visit = graph.visit(&view(eye, Vec3::new(-20.0, 1.0, 0.0)));
        assert!(visit.reached[0] && visit.reached[1]);
    }
}
