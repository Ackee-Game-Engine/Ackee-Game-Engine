//! What a bake is asked for: agent types, bake settings, the input geometry, links, area volumes
//! and query filters.

use glam::{Quat, Vec3};

/// Area ids are `0..MAX_AREAS`.
pub const MAX_AREAS: usize = 64;
/// Not walkable. A span or polygon with this area is not part of the mesh.
pub const AREA_NULL: u8 = 0;
/// Plain walkable ground: what every walkable triangle is unless a volume paints it.
pub const AREA_WALKABLE: u8 = 1;
/// The most vertices a navigation polygon has.
pub const MAX_VERTS_PER_POLY: usize = 6;

/// One kind of agent: its size and what it can step, climb and drop.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentType {
    /// Looked up by name from gameplay.
    pub name: String,
    /// Kept this far from every wall, in metres.
    pub radius: f32,
    /// The clearance it needs overhead, in metres.
    pub height: f32,
    /// The highest step it walks up without a link, in metres.
    pub step_height: f32,
    /// The steepest slope it walks, in degrees.
    pub max_slope: f32,
    /// Ledges this high or lower get generated one-way `drop` links to the floor below. Zero
    /// generates none.
    pub drop_height: f32,
    /// Walls this high or lower get generated two-way `climb` links. Zero generates none.
    pub climb_height: f32,
    /// A flying agent: it gets a 3D occupancy grid rather than a walking mesh.
    pub fly: bool,
}

impl AgentType {
    /// A human-sized walking agent.
    pub fn human(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            radius: 0.4,
            height: 1.8,
            step_height: 0.45,
            max_slope: 45.0,
            drop_height: 0.0,
            climb_height: 0.0,
            fly: false,
        }
    }
}

/// How finely and in what pieces the world is baked.
#[derive(Debug, Clone, PartialEq)]
pub struct BakeSettings {
    /// The voxel's width and depth, in metres.
    pub cell_size: f32,
    /// The voxel's height, in metres.
    pub cell_height: f32,
    /// A tile's width and depth, in cells.
    pub tile_size: u32,
    /// The corner of the baked box with the lowest coordinates.
    pub bounds_min: Vec3,
    /// The corner of the baked box with the highest coordinates.
    pub bounds_max: Vec3,
    /// Islands of fewer cells than this are dropped, unless they touch the tile's border.
    pub min_region_area: u32,
    /// Regions of fewer cells than this are merged into a neighbour.
    pub merge_region_area: u32,
    /// Walls are split into edges no longer than this, in metres. Zero leaves them whole.
    pub max_edge_len: f32,
    /// How far a simplified wall may stray from the voxel outline, in cells.
    pub max_edge_error: f32,
    /// The spacing of the detail mesh's height samples, in metres. Zero skips the detail mesh.
    pub detail_sample_dist: f32,
    /// How far the detail mesh may stray from the voxel floor, in metres.
    pub detail_max_error: f32,
    /// A flying agent's grid cell, in metres (at least twice its radius is used).
    pub fly_cell_size: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        Self {
            cell_size: 0.3,
            cell_height: 0.2,
            tile_size: 48,
            bounds_min: Vec3::splat(-50.0),
            bounds_max: Vec3::splat(50.0),
            min_region_area: 64,
            merge_region_area: 400,
            max_edge_len: 12.0,
            max_edge_error: 1.3,
            detail_sample_dist: 1.8,
            detail_max_error: 0.2,
            fly_cell_size: 1.0,
        }
    }
}

/// What is not walking. The numbers are stored and cross the ABI, so they are fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum LinkKind {
    /// A jump across a gap or onto something.
    Jump = 0,
    /// A drop off a ledge.
    Drop = 1,
    /// A ladder.
    Ladder = 2,
    /// A lift or an elevator.
    Lift = 3,
    /// Climbing a wall or crossing a ceiling.
    Climb = 4,
    /// Anything else the game handles itself.
    Custom = 5,
}

impl LinkKind {
    /// Every kind, in number order.
    pub const ALL: [LinkKind; 6] = [
        LinkKind::Jump,
        LinkKind::Drop,
        LinkKind::Ladder,
        LinkKind::Lift,
        LinkKind::Climb,
        LinkKind::Custom,
    ];

    /// The kind with this number.
    pub fn from_u8(value: u8) -> Option<Self> {
        Self::ALL.get(value as usize).copied()
    }

    /// The kind's name as scenes write it.
    pub fn name(self) -> &'static str {
        match self {
            LinkKind::Jump => "jump",
            LinkKind::Drop => "drop",
            LinkKind::Ladder => "ladder",
            LinkKind::Lift => "lift",
            LinkKind::Climb => "climb",
            LinkKind::Custom => "custom",
        }
    }

    /// The kind a scene names.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// This kind's bit in [`QueryFilter::excluded_links`].
    pub fn bit(self) -> u32 {
        1 << self as u32
    }
}

/// Two points joined by something that is not walking.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkDesc {
    /// Where the link starts.
    pub start: Vec3,
    /// Where it lands.
    pub end: Vec3,
    /// Each end snaps to the mesh within this distance.
    pub radius: f32,
    /// Usable both ways.
    pub bidirectional: bool,
    /// What it is.
    pub kind: LinkKind,
    /// Its area, for costs and exclusions.
    pub area: u8,
    /// Multiplies the link's length into its cost.
    pub cost: f32,
    /// One bit per agent type (by index) that may use it.
    pub agents: u64,
    /// The game's name for it (the engine uses the entity's bits); handed back with the path.
    pub id: u64,
    /// A disabled link is not searched.
    pub enabled: bool,
}

impl LinkDesc {
    /// A link usable by every agent, enabled, with cost 1.
    pub fn new(start: Vec3, end: Vec3, kind: LinkKind, bidirectional: bool) -> Self {
        Self {
            start,
            end,
            radius: 0.8,
            bidirectional,
            kind,
            area: AREA_WALKABLE,
            cost: 1.0,
            agents: u64::MAX,
            id: 0,
            enabled: true,
        }
    }
}

/// A box that paints an area onto the spans inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaVolume {
    /// The box's centre.
    pub center: Vec3,
    /// Its orientation.
    pub rotation: Quat,
    /// Half its size along each of its own axes.
    pub half_extents: Vec3,
    /// The area painted. [`AREA_NULL`] cuts a hole.
    pub area: u8,
}

impl AreaVolume {
    /// Whether `point` is inside the box.
    pub fn contains(&self, point: Vec3) -> bool {
        let local = self.rotation.inverse() * (point - self.center);
        local.x.abs() <= self.half_extents.x
            && local.y.abs() <= self.half_extents.y
            && local.z.abs() <= self.half_extents.z
    }

    /// The box's bounds in world space.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for i in 0..8 {
            let sign = Vec3::new(
                if i & 1 == 0 { -1.0 } else { 1.0 },
                if i & 2 == 0 { -1.0 } else { 1.0 },
                if i & 4 == 0 { -1.0 } else { 1.0 },
            );
            let corner = self.center + self.rotation * (self.half_extents * sign);
            min = min.min(corner);
            max = max.max(corner);
        }
        (min, max)
    }
}

/// Everything a bake reads: a triangle soup, the volumes that paint it and the links over it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavInput {
    /// World-space positions.
    pub vertices: Vec<Vec3>,
    /// Indices into [`NavInput::vertices`]. Either winding: colliders are two-sided.
    pub triangles: Vec<[u32; 3]>,
    /// One per triangle: [`AREA_WALKABLE`] (walkable where not too steep) or [`AREA_NULL`] (it
    /// blocks but is never stood on).
    pub areas: Vec<u8>,
    /// Area volumes, applied in order (a later one paints over an earlier one).
    pub volumes: Vec<AreaVolume>,
    /// Off-mesh links.
    pub links: Vec<LinkDesc>,
}

impl NavInput {
    /// Adds a triangle list with every triangle given `area`.
    pub fn add_mesh(&mut self, vertices: &[Vec3], triangles: &[[u32; 3]], area: u8) {
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(vertices);
        for tri in triangles {
            self.triangles
                .push([tri[0] + base, tri[1] + base, tri[2] + base]);
            self.areas.push(area);
        }
    }

    /// Adds an axis-aligned box as twelve triangles.
    pub fn add_box(&mut self, min: Vec3, max: Vec3) {
        self.add_oriented_box(
            (min + max) * 0.5,
            Quat::IDENTITY,
            (max - min) * 0.5,
            AREA_WALKABLE,
        );
    }

    /// Adds an oriented box as twelve triangles.
    pub fn add_oriented_box(&mut self, center: Vec3, rotation: Quat, half: Vec3, area: u8) {
        let mut corners = [Vec3::ZERO; 8];
        for (i, corner) in corners.iter_mut().enumerate() {
            let sign = Vec3::new(
                if i & 1 == 0 { -1.0 } else { 1.0 },
                if i & 2 == 0 { -1.0 } else { 1.0 },
                if i & 4 == 0 { -1.0 } else { 1.0 },
            );
            *corner = center + rotation * (half * sign);
        }
        // Faces as quads of corner indices (bit 0 = x, bit 1 = y, bit 2 = z), outward winding.
        const QUADS: [[u32; 4]; 6] = [
            [0, 4, 6, 2], // -x
            [1, 3, 7, 5], // +x
            [0, 1, 5, 4], // -y
            [2, 6, 7, 3], // +y
            [0, 2, 3, 1], // -z
            [4, 5, 7, 6], // +z
        ];
        // The underside is not floor: a solid is stood on from above only.
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(&corners);
        for (f, q) in QUADS.iter().enumerate() {
            let face_area = if f == 2 { AREA_NULL } else { area };
            for tri in [[q[0], q[1], q[2]], [q[0], q[2], q[3]]] {
                self.triangles
                    .push([tri[0] + base, tri[1] + base, tri[2] + base]);
                self.areas.push(face_area);
            }
        }
    }

    /// The bounds of every vertex, or `None` for an empty input.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let first = *self.vertices.first()?;
        let mut min = first;
        let mut max = first;
        for &v in &self.vertices {
            min = min.min(v);
            max = max.max(v);
        }
        Some((min, max))
    }
}

/// What a query may cross and what it costs. Every agent type has one, changeable at run time.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryFilter {
    /// Multiplies distance walked through each area. Should be at least a small positive number.
    pub area_cost: [f32; MAX_AREAS],
    /// One bit per area the agent may not enter.
    pub excluded_areas: u64,
    /// One bit per [`LinkKind`] the agent may not take.
    pub excluded_links: u32,
}

impl Default for QueryFilter {
    fn default() -> Self {
        Self {
            area_cost: [1.0; MAX_AREAS],
            excluded_areas: 1 << AREA_NULL,
            excluded_links: 0,
        }
    }
}

impl QueryFilter {
    /// Whether an area can be entered.
    pub fn passable(&self, area: u8) -> bool {
        (area as usize) < MAX_AREAS && self.excluded_areas & (1u64 << area) == 0
    }

    /// The cost of walking `distance` through `area`.
    pub fn cost(&self, area: u8, distance: f32) -> f32 {
        distance * self.area_cost[(area as usize).min(MAX_AREAS - 1)]
    }

    /// The cheapest multiplier over every area that can be entered, which scales the A*
    /// heuristic so it never overestimates.
    pub fn min_cost(&self) -> f32 {
        let mut min = f32::INFINITY;
        for (area, &cost) in self.area_cost.iter().enumerate() {
            if self.passable(area as u8) && cost < min {
                min = cost;
            }
        }
        if min.is_finite() {
            min.clamp(1e-3, 1.0)
        } else {
            1.0
        }
    }
}

/// The cosine of `degrees`, from a fixed series in `f64`, so a slope limit gives the same bits
/// on every platform's maths library.
pub fn det_cos_degrees(degrees: f32) -> f32 {
    let x = (degrees as f64).clamp(0.0, 180.0) * (std::f64::consts::PI / 180.0);
    // cos x = sum (-1)^n x^2n / (2n)!, to far past f32 precision on [0, pi].
    let x2 = x * x;
    let mut term = 1.0f64;
    let mut sum = 1.0f64;
    for n in 1..20 {
        let k = (2 * n) as f64;
        term *= -x2 / ((k - 1.0) * k);
        sum += term;
    }
    sum as f32
}

/// FNV-1a over bytes, the hash every golden value and input key uses.
#[derive(Debug, Clone, Copy)]
pub struct Fnv(pub u64);

impl Default for Fnv {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Fnv {
    /// Mixes in bytes.
    pub fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// Mixes in a `u32`, little-endian.
    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }

    /// Mixes in a `u64`, little-endian.
    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    /// Mixes in an `f32` by its bits.
    pub fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }

    /// Mixes in a vector.
    pub fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }

    /// Mixes in a string with its length.
    pub fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
}

/// A hash of everything a bake depends on, stored in the baked file so a stale one is noticed.
/// Links are left out: they are connected at load, not baked.
pub fn input_hash(input: &NavInput, settings: &BakeSettings, agents: &[AgentType]) -> u64 {
    let mut h = Fnv::default();
    h.u32(crate::FORMAT_VERSION);
    h.f32(settings.cell_size);
    h.f32(settings.cell_height);
    h.u32(settings.tile_size);
    h.vec3(settings.bounds_min);
    h.vec3(settings.bounds_max);
    h.u32(settings.min_region_area);
    h.u32(settings.merge_region_area);
    h.f32(settings.max_edge_len);
    h.f32(settings.max_edge_error);
    h.f32(settings.detail_sample_dist);
    h.f32(settings.detail_max_error);
    h.f32(settings.fly_cell_size);
    h.u32(agents.len() as u32);
    for a in agents {
        h.str(&a.name);
        h.f32(a.radius);
        h.f32(a.height);
        h.f32(a.step_height);
        h.f32(a.max_slope);
        h.f32(a.drop_height);
        h.f32(a.climb_height);
        h.u32(a.fly as u32);
    }
    h.u32(input.vertices.len() as u32);
    for &v in &input.vertices {
        h.vec3(v);
    }
    h.u32(input.triangles.len() as u32);
    for (t, &area) in input.triangles.iter().zip(&input.areas) {
        h.u32(t[0]);
        h.u32(t[1]);
        h.u32(t[2]);
        h.bytes(&[area]);
    }
    h.u32(input.volumes.len() as u32);
    for v in &input.volumes {
        h.vec3(v.center);
        h.f32(v.rotation.x);
        h.f32(v.rotation.y);
        h.f32(v.rotation.z);
        h.f32(v.rotation.w);
        h.vec3(v.half_extents);
        h.bytes(&[v.area]);
    }
    // Links are not baked -- they are joined to the mesh when it is loaded, from the scene as
    // it is -- and their ids are entity ids, which differ between two worlds holding the same
    // scene. So they are not part of what makes a baked file current.
    h.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_series_cosine_matches_the_library_one() {
        for d in [0.0f32, 10.0, 30.0, 45.0, 60.0, 89.0, 90.0, 120.0, 180.0] {
            let lib = (d.to_radians()).cos();
            assert!((det_cos_degrees(d) - lib).abs() < 1e-6, "{d}");
        }
    }

    #[test]
    fn a_box_volume_contains_its_centre_and_not_past_its_corner() {
        let v = AreaVolume {
            center: Vec3::new(1.0, 0.0, 1.0),
            rotation: Quat::from_rotation_y(0.5),
            half_extents: Vec3::new(1.0, 1.0, 2.0),
            area: 3,
        };
        assert!(v.contains(Vec3::new(1.0, 0.5, 1.0)));
        assert!(!v.contains(Vec3::new(4.0, 0.0, 4.0)));
        let (min, max) = v.bounds();
        assert!(min.x < 0.5 && max.z > 2.5);
    }

    #[test]
    fn the_input_hash_sees_a_moved_vertex() {
        let mut input = NavInput::default();
        input.add_box(Vec3::ZERO, Vec3::ONE);
        let settings = BakeSettings::default();
        let agents = [AgentType::human("a")];
        let a = input_hash(&input, &settings, &agents);
        input.vertices[3].y += 0.001;
        assert_ne!(a, input_hash(&input, &settings, &agents));
    }

    #[test]
    fn the_filter_scales_the_heuristic_by_its_cheapest_area() {
        let mut f = QueryFilter::default();
        assert_eq!(f.min_cost(), 1.0);
        f.area_cost[3] = 0.5;
        assert_eq!(f.min_cost(), 0.5);
        f.excluded_areas |= 1 << 3;
        assert_eq!(f.min_cost(), 1.0);
    }
}
