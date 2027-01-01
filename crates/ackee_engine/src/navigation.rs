//! Navigation in a running scene (Phase 27, [ADR 0055](../../../docs/adr/0055-navigation-meshes.md)).
//!
//! A scene with an `environment.navigation` section gets a [`NavWorld`] resource when it is
//! spawned: the cooked `<scene>.nav` beside the scene when its input hash matches what the
//! world holds, and a bake otherwise. The input is collected **from the world**, not from the
//! scene file — every non-sensor collider on a fixed body or no body, mesh colliders through
//! their [`ColliderMesh`], terrain from its heights — so the editor, the cook and the player,
//! which all spawn the scene the same way, collect the same triangles.
//!
//! Gameplay asks for a box to be rebuilt ([`NavWorld::request_rebuild`], ABI 1.17); the
//! requests are served by [`serve_rebuilds`] in `PostUpdate`, after the frame's despawns,
//! in the order they were made.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_nav::{
    AREA_NULL, AREA_WALKABLE, AgentNav, AgentType, AreaVolume, BakeSettings, LinkDesc, LinkKind,
    MAX_AREAS, NavData, NavInput, NavWorld, QueryFilter,
};
use ackee_physics::{Collider, ColliderMesh, RigidBody};
use ackee_scene::format::{BodyKind, ShapeDesc};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::navigation::{NavAreaDesc, NavLinkDesc, NavLinkKindDesc, NavigationDesc};

/// A `nav_link` section on an entity.
#[derive(Debug, Clone, PartialEq)]
pub struct NavLink(pub NavLinkDesc);

impl Component for NavLink {}

/// A `nav_area` section on an entity.
#[derive(Debug, Clone, PartialEq)]
pub struct NavArea(pub NavAreaDesc);

impl Component for NavArea {}

/// The scene's navigation section, kept for rebakes. Present exactly when [`NavWorld`] is.
#[derive(Debug, Clone, PartialEq)]
pub struct NavigationSettings(pub NavigationDesc);

/// While this resource is in the world, spawning a scene does not build its navigation: the
/// cook and the command line bake it themselves (through the cache, or to a file) and would
/// otherwise bake it twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeferNavigation;

/// Where the navigation came from when the scene loaded, for the report and the tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavOrigin {
    /// The cooked file beside the scene.
    Cooked,
    /// Baked at load: there was no cooked file, or it was stale.
    Baked,
}

/// How the scene's navigation was made, and how long it took.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavLoadInfo {
    /// Cooked or baked.
    pub origin: NavOrigin,
    /// Milliseconds spent collecting the input and baking or reading.
    pub millis: f64,
}

/// The navigation overlay: polygons tinted by area, links and a test path, drawn with the
/// runtime debug lines while `enabled`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavDebugDraw {
    /// Draw at all.
    pub enabled: bool,
    /// The agent type whose mesh is drawn.
    pub agent: usize,
    /// A path to draw between two points, found each frame.
    pub path: Option<(Vec3, Vec3)>,
}

#[derive(Debug, Default)]
struct NavTerrainCache(BTreeMap<PathBuf, Arc<ackee_terrain::TerrainAsset>>);

/// Each static collider's and terrain's triangles as the last collection made them, by entity,
/// with what they were made from (the entity's world transform and its shape, or the terrain's
/// file and place): a rebuild collects the input again, and of a level's thousands of colliders
/// it is the few that changed it has to make again.
#[derive(Default)]
struct NavChunkCache(std::collections::HashMap<u64, CachedChunk>);

struct CachedChunk {
    made_from: String,
    /// The chunk, its key and its bounds; `None` for a collider with nothing to give.
    chunk: Option<(u64, Chunk, (Vec3, Vec3))>,
}

/// The file a scene's navigation is cooked to: `main_street.ron` gives `main_street.nav`.
pub fn nav_file_for(scene: &Path) -> PathBuf {
    scene.with_extension("nav")
}

/// The agent types a section names, in its order.
pub fn agent_types(desc: &NavigationDesc) -> Vec<AgentType> {
    desc.agents
        .iter()
        .map(|a| AgentType {
            name: a.name.clone(),
            radius: a.radius.max(0.0),
            height: a.height.max(0.1),
            step_height: a.step_height.max(0.0),
            max_slope: a.max_slope.clamp(0.0, 89.0),
            drop_height: a.drop_height.max(0.0),
            climb_height: a.climb_height.max(0.0),
            fly: a.fly,
        })
        .collect()
}

/// Area names by id: `none`, `walkable`, then the section's own.
pub fn area_names(desc: &NavigationDesc) -> Vec<String> {
    let mut names = vec![String::new(); MAX_AREAS];
    names[0] = "none".into();
    names[1] = "walkable".into();
    for area in &desc.areas {
        if (2..MAX_AREAS).contains(&(area.id as usize)) {
            names[area.id as usize] = area.name.clone();
        } else {
            ackee_core::log::warn!(area = %area.name, id = area.id, "a navigation area's id is not 2 to 63");
        }
    }
    names
}

fn area_id(names: &[String], name: &str) -> Option<u8> {
    if name.is_empty() {
        return Some(AREA_WALKABLE);
    }
    names.iter().position(|n| n == name).map(|i| i as u8)
}

/// Each agent type's filter: the area types' costs, the agent's own over them, and what it may
/// not enter or take.
pub fn filters(desc: &NavigationDesc) -> Vec<QueryFilter> {
    let names = area_names(desc);
    desc.agents
        .iter()
        .map(|agent| {
            let mut filter = QueryFilter::default();
            for area in &desc.areas {
                if (area.id as usize) < MAX_AREAS {
                    filter.area_cost[area.id as usize] = area.cost.max(0.001);
                }
            }
            for cost in &agent.area_costs {
                match area_id(&names, &cost.area) {
                    Some(id) => filter.area_cost[id as usize] = cost.cost.max(0.001),
                    None => ackee_core::log::warn!(area = %cost.area, agent = %agent.name, "a navigation cost names no area"),
                }
            }
            for name in &agent.excluded_areas {
                match area_id(&names, name) {
                    Some(id) => filter.excluded_areas |= 1u64 << id,
                    None => ackee_core::log::warn!(area = %name, agent = %agent.name, "an excluded area is not one the scene has"),
                }
            }
            for name in &agent.excluded_links {
                match LinkKind::from_name(name) {
                    Some(kind) => filter.excluded_links |= kind.bit(),
                    None => ackee_core::log::warn!(link = %name, agent = %agent.name, "an excluded link kind is not one there is"),
                }
            }
            filter
        })
        .collect()
}

/// The bake settings a section asks for, over `input`'s bounds when it gives none.
pub fn bake_settings(desc: &NavigationDesc, input: &NavInput) -> BakeSettings {
    let (min, max) = match desc.bounds {
        Some(b) => (Vec3::from(b.min), Vec3::from(b.max)),
        None => {
            let (min, max) = input
                .bounds()
                .unwrap_or((Vec3::splat(-1.0), Vec3::splat(1.0)));
            let tallest = desc.agents.iter().map(|a| a.height).fold(2.0f32, f32::max);
            (
                min - Vec3::new(1.0, 1.0, 1.0),
                max + Vec3::new(1.0, tallest + 1.0, 1.0),
            )
        }
    };
    let cell_area = desc.cell_size.max(0.01).powi(2);
    BakeSettings {
        cell_size: desc.cell_size.max(0.01),
        cell_height: desc.cell_height.max(0.01),
        tile_size: desc.tile_size.clamp(8, 1024),
        bounds_min: min.min(max),
        bounds_max: min.max(max),
        min_region_area: (desc.min_region_area / cell_area).round().max(0.0) as u32,
        merge_region_area: (desc.merge_region_area / cell_area).round().max(0.0) as u32,
        max_edge_len: desc.max_edge_len.max(0.0),
        max_edge_error: desc.max_edge_error.max(0.1),
        detail_sample_dist: desc.detail_sample_dist.max(0.0),
        detail_max_error: desc.detail_max_error.max(0.01),
        fly_cell_size: desc.fly_cell_size.max(0.1),
    }
}

fn link_kind(kind: NavLinkKindDesc) -> LinkKind {
    match kind {
        NavLinkKindDesc::Jump => LinkKind::Jump,
        NavLinkKindDesc::Drop => LinkKind::Drop,
        NavLinkKindDesc::Ladder => LinkKind::Ladder,
        NavLinkKindDesc::Lift => LinkKind::Lift,
        NavLinkKindDesc::Climb => LinkKind::Climb,
        NavLinkKindDesc::Custom => LinkKind::Custom,
    }
}

/// Whether an entity's collider stands still: no body, or a fixed one, on it or above it, and
/// no character controller (which makes it kinematic).
pub(crate) fn is_static(world: &World, entity: Entity) -> bool {
    let mut current = Some(entity);
    while let Some(e) = current {
        if world.has::<ackee_physics::CharacterController>(e) {
            return false;
        }
        if let Some(body) = world.get::<RigidBody>(e) {
            return body.0.kind == BodyKind::Fixed;
        }
        current = world.get::<ackee_scene::Parent>(e).map(|p| p.0);
    }
    true
}

/// One collider's triangles, in world space, before they join the input.
#[derive(Debug, Default, Clone)]
struct Chunk {
    vertices: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    areas: Vec<u8>,
}

impl Chunk {
    /// Adds a closed convex solid's triangles: faces whose outward normal points down are not
    /// floor, whatever their winding.
    fn add_solid(&mut self, vertices: &[Vec3], triangles: &[[u32; 3]]) {
        if vertices.is_empty() {
            return;
        }
        let centre = vertices.iter().copied().sum::<Vec3>() / vertices.len() as f32;
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(vertices);
        for t in triangles {
            let (a, b, c) = (
                vertices[t[0] as usize],
                vertices[t[1] as usize],
                vertices[t[2] as usize],
            );
            let mut n = (b - a).cross(c - a);
            if n.dot((a + b + c) / 3.0 - centre) < 0.0 {
                n = -n;
            }
            self.triangles.push([t[0] + base, t[1] + base, t[2] + base]);
            self.areas
                .push(if n.y < 0.0 { AREA_NULL } else { AREA_WALKABLE });
        }
    }

    /// Adds two-sided surface triangles: either side can be stood on.
    fn add_surface(&mut self, vertices: &[Vec3], triangles: &[[u32; 3]]) {
        let base = self.vertices.len() as u32;
        self.vertices.extend_from_slice(vertices);
        for t in triangles {
            self.triangles.push([t[0] + base, t[1] + base, t[2] + base]);
            self.areas.push(AREA_WALKABLE);
        }
    }

    /// Its vertices' bounds.
    fn bounds(&self) -> (Vec3, Vec3) {
        self.vertices.iter().fold(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |(lo, hi), &v| (lo.min(v), hi.max(v)),
        )
    }

    /// The triangles whose bounds reach into `min..max`, in their order, with the vertices
    /// they use.
    fn within(&self, min: Vec3, max: Vec3) -> Chunk {
        let mut out = Chunk::default();
        let mut remap = vec![u32::MAX; self.vertices.len()];
        for (t, area) in self.triangles.iter().zip(&self.areas) {
            let v = t.map(|i| self.vertices[i as usize]);
            let (lo, hi) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
            if hi.x < min.x
                || lo.x > max.x
                || hi.y < min.y
                || lo.y > max.y
                || hi.z < min.z
                || lo.z > max.z
            {
                continue;
            }
            let corner = t.map(|i| {
                let slot = &mut remap[i as usize];
                if *slot == u32::MAX {
                    *slot = out.vertices.len() as u32;
                    out.vertices.push(self.vertices[i as usize]);
                }
                *slot
            });
            out.triangles.push(corner);
            out.areas.push(*area);
        }
        out
    }

    fn key(&self) -> u64 {
        let mut h = ackee_nav::config::Fnv::default();
        for v in &self.vertices {
            h.vec3(*v);
        }
        for t in &self.triangles {
            h.u32(t[0]);
            h.u32(t[1]);
            h.u32(t[2]);
        }
        h.bytes(&self.areas);
        h.0
    }
}

/// A ring of `segments` points of `radius` at height `y` around the Y axis.
fn ring(radius: f32, y: f32, segments: usize) -> impl Iterator<Item = Vec3> {
    (0..segments).map(move |i| {
        // A fixed table of directions rather than library trigonometry, so the points are the
        // same bits everywhere: the 12 directions of a clock face.
        const DIRS: [(f32, f32); 12] = [
            (1.0, 0.0),
            (0.866_025_4, 0.5),
            (0.5, 0.866_025_4),
            (0.0, 1.0),
            (-0.5, 0.866_025_4),
            (-0.866_025_4, 0.5),
            (-1.0, 0.0),
            (-0.866_025_4, -0.5),
            (-0.5, -0.866_025_4),
            (0.0, -1.0),
            (0.5, -0.866_025_4),
            (0.866_025_4, -0.5),
        ];
        let (c, s) = DIRS[(i * 12 / segments) % 12];
        Vec3::new(c * radius, y, s * radius)
    })
}

/// A prism or frustum between rings at `y0` (radius `r0`) and `y1` (radius `r1`), capped.
fn frustum(r0: f32, y0: f32, r1: f32, y1: f32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    const N: u32 = 12;
    let mut v: Vec<Vec3> = ring(r0, y0, N as usize).collect();
    v.extend(ring(r1, y1, N as usize));
    let bottom = v.len() as u32;
    v.push(Vec3::new(0.0, y0, 0.0));
    let top = v.len() as u32;
    v.push(Vec3::new(0.0, y1, 0.0));
    let mut t = Vec::new();
    for i in 0..N {
        let j = (i + 1) % N;
        t.push([i, j, N + j]);
        t.push([i, N + j, N + i]);
        t.push([bottom, j, i]);
        t.push([top, N + i, N + j]);
    }
    (v, t)
}

/// A capsule or ball as a stack of rings: `half` the cylinder's half-height (0 for a ball).
fn capsule(half: f32, radius: f32) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    // Rings at the cap's latitudes: sin and cos of 0, 30, 60 degrees.
    const LAT: [(f32, f32); 3] = [(0.0, 1.0), (0.5, 0.866_025_4), (0.866_025_4, 0.5)];
    let mut rings: Vec<(f32, f32)> = Vec::new();
    for &(s, c) in LAT.iter().rev() {
        rings.push((-half - s * radius, c * radius));
    }
    for &(s, c) in LAT.iter() {
        rings.push((half + s * radius, c * radius));
    }
    let mut v = Vec::new();
    for &(y, r) in &rings {
        v.extend(ring(r, y, 12));
    }
    let bottom = v.len() as u32;
    v.push(Vec3::new(0.0, -half - radius, 0.0));
    let top = v.len() as u32;
    v.push(Vec3::new(0.0, half + radius, 0.0));
    let mut t = Vec::new();
    let n = 12u32;
    for k in 0..rings.len() as u32 - 1 {
        for i in 0..n {
            let j = (i + 1) % n;
            let (a, b) = (k * n, (k + 1) * n);
            t.push([a + i, a + j, b + j]);
            t.push([a + i, b + j, b + i]);
        }
    }
    let last = (rings.len() as u32 - 1) * n;
    for i in 0..n {
        let j = (i + 1) % n;
        t.push([bottom, j, i]);
        t.push([top, last + i, last + j]);
    }
    (v, t)
}

fn box_mesh(half: Vec3) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let v: Vec<Vec3> = (0..8)
        .map(|i| {
            half * Vec3::new(
                if i & 1 == 0 { -1.0 } else { 1.0 },
                if i & 2 == 0 { -1.0 } else { 1.0 },
                if i & 4 == 0 { -1.0 } else { 1.0 },
            )
        })
        .collect();
    const QUADS: [[u32; 4]; 6] = [
        [0, 4, 6, 2],
        [1, 3, 7, 5],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 2, 3, 1],
        [4, 5, 7, 6],
    ];
    let mut t = Vec::new();
    for q in QUADS {
        t.push([q[0], q[1], q[2]]);
        t.push([q[0], q[2], q[3]]);
    }
    (v, t)
}

fn height_field_mesh(
    size: [f32; 3],
    rows: u32,
    columns: u32,
    heights: &[f32],
) -> (Vec<Vec3>, Vec<[u32; 3]>) {
    let (rows, columns) = (rows.max(2), columns.max(2));
    let mut v = Vec::with_capacity((rows * columns) as usize);
    for r in 0..rows {
        for c in 0..columns {
            let x = -size[0] * 0.5 + size[0] * c as f32 / (columns - 1) as f32;
            let z = -size[2] * 0.5 + size[2] * r as f32 / (rows - 1) as f32;
            let h = heights
                .get((r * columns + c) as usize)
                .copied()
                .unwrap_or(0.0)
                * size[1];
            v.push(Vec3::new(x, h, z));
        }
    }
    let mut t = Vec::new();
    for r in 0..rows - 1 {
        for c in 0..columns - 1 {
            let i = r * columns + c;
            t.push([i, i + columns, i + 1]);
            t.push([i + 1, i + columns, i + columns + 1]);
        }
    }
    (v, t)
}

/// The world-space triangles of one collider, or `None` for a shape that has none.
fn collider_chunk(world: &World, entity: Entity, shape: &ShapeDesc) -> Option<Chunk> {
    let transform = world_transform(world, entity)?;
    let rigid = |p: Vec3| transform.translation + transform.rotation * p;
    let scaled = |p: Vec3| transform.translation + transform.rotation * (p * transform.scale);
    let mut chunk = Chunk::default();
    match shape {
        ShapeDesc::Cuboid { half_extents } => {
            let (v, t) = box_mesh(Vec3::from(*half_extents));
            chunk.add_solid(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::RoundCuboid {
            half_extents,
            border_radius,
        } => {
            let (v, t) = box_mesh(Vec3::from(*half_extents) + Vec3::splat(*border_radius));
            chunk.add_solid(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::Ball { radius } => {
            let (v, t) = capsule(0.0, *radius);
            chunk.add_solid(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::Capsule {
            half_height,
            radius,
        } => {
            let (v, t) = capsule(*half_height, *radius);
            chunk.add_solid(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::Cylinder {
            half_height,
            radius,
        } => {
            let (v, t) = frustum(*radius, -half_height, *radius, *half_height);
            chunk.add_solid(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::Cone {
            half_height,
            radius,
        } => {
            let (v, t) = frustum(*radius, -half_height, 0.0, *half_height);
            chunk.add_solid(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::HeightField {
            size,
            rows,
            columns,
            heights,
        } => {
            let (v, t) = height_field_mesh(*size, *rows, *columns, heights);
            chunk.add_surface(&v.into_iter().map(rigid).collect::<Vec<_>>(), &t);
        }
        ShapeDesc::TriMesh { .. } => {
            let mesh = world.get::<ColliderMesh>(entity)?;
            let v: Vec<Vec3> = mesh.0.vertices.iter().map(|&p| scaled(p)).collect();
            chunk.add_surface(&v, &mesh.0.indices);
        }
        ShapeDesc::ConvexHull { .. } => {
            let mesh = world.get::<ColliderMesh>(entity)?;
            let points: Vec<Vec3> = mesh.0.vertices.iter().map(|&p| scaled(p)).collect();
            let (v, t) = ackee_physics::convex_hull_triangles(&points);
            chunk.add_solid(&v, &t);
        }
    }
    (!chunk.triangles.is_empty()).then_some(chunk)
}

/// A terrain's tiles as the game now has them: what it changed over what the files hold.
struct LiveTiles<'a> {
    asset: &'a ackee_terrain::TerrainAsset,
    changed: BTreeMap<(u32, u32), Arc<ackee_terrain::TileData>>,
}

impl ackee_terrain::TileSource for LiveTiles<'_> {
    fn tiles(&self) -> (u32, u32) {
        self.asset.manifest.tiles
    }

    fn tile(&self, x: u32, z: u32) -> Option<&ackee_terrain::TileData> {
        match self.changed.get(&(x, z)) {
            Some(tile) => Some(tile),
            None => ackee_terrain::TileSource::tile(self.asset, x, z),
        }
    }
}

/// Whether the game changed any of a terrain's ground.
fn is_edited(world: &World, terrain: Entity) -> bool {
    world
        .get::<ackee_terrain::TerrainStream>(terrain)
        .is_some_and(|stream| stream.0.changed_tiles().next().is_some())
}

/// A terrain's surface inside the bounds, sampled on its own grid (no finer than half a metre):
/// all of it, or the cells that reach into `reach`.
fn terrain_chunk(
    world: &mut World,
    entity: Entity,
    bounds: Option<(Vec3, Vec3)>,
    reach: Option<(Vec3, Vec3)>,
) -> Option<Chunk> {
    let terrain = world.get::<ackee_terrain::Terrain>(entity)?.clone();
    let origin = world_transform(world, entity)?.translation;
    if world.resource::<NavTerrainCache>().is_none() {
        world.insert_resource(NavTerrainCache::default());
    }
    let cache = world
        .resource_mut::<NavTerrainCache>()
        .expect("inserted above");
    let asset = match cache.0.get(&terrain.asset) {
        Some(asset) => asset.clone(),
        None => match ackee_terrain::TerrainAsset::load(&terrain.asset) {
            Ok(asset) => {
                let asset = Arc::new(asset);
                cache.0.insert(terrain.asset.clone(), asset.clone());
                asset
            }
            Err(error) => {
                ackee_core::log::warn!(%error, "navigation cannot read the terrain");
                return None;
            }
        },
    };
    let layout = terrain.layout(&asset.manifest);
    let live = LiveTiles {
        asset: &asset,
        changed: world
            .get::<ackee_terrain::TerrainStream>(entity)
            .map(|stream| {
                let changed = stream.0.changed_tiles();
                changed.map(|(tile, data)| (tile, data.clone())).collect()
            })
            .unwrap_or_default(),
    };
    let query = ackee_terrain::TerrainQuery::new(layout, &live);
    let [width, depth] = layout.extent();
    let step = layout.cell_size().max(0.5);
    let (mut x0, mut z0) = (-width * 0.5, -depth * 0.5);
    let (mut x1, mut z1) = (width * 0.5, depth * 0.5);
    if let Some((min, max)) = bounds {
        x0 = x0.max(min.x - origin.x);
        z0 = z0.max(min.z - origin.z);
        x1 = x1.min(max.x - origin.x);
        z1 = z1.min(max.z - origin.z);
    }
    if x1 <= x0 || z1 <= z0 {
        return None;
    }
    let nx = ((x1 - x0) / step).ceil() as u32 + 1;
    let nz = ((z1 - z0) / step).ceil() as u32 + 1;
    // The part in reach is on the same grid as the whole.
    let span = |from: f32, n: u32, lo: f32, hi: f32| {
        let first = ((lo - from) / step).floor().clamp(0.0, (n - 1) as f32) as u32;
        let last = ((hi - from) / step).ceil().clamp(0.0, (n - 1) as f32) as u32;
        first..last + 1
    };
    let (columns, rows) = match reach {
        Some((min, max)) => (
            span(x0, nx, min.x - origin.x, max.x - origin.x),
            span(z0, nz, min.z - origin.z, max.z - origin.z),
        ),
        None => (0..nx, 0..nz),
    };
    let (x_limit, z_limit) = (x1, z1);
    let part = (
        x0 + columns.start as f32 * step,
        z0 + rows.start as f32 * step,
        (x0 + (columns.end - 1) as f32 * step).min(x1),
        (z0 + (rows.end - 1) as f32 * step).min(z1),
    );
    let (nx, nz) = (columns.len() as u32, rows.len() as u32);
    let mut v = Vec::with_capacity((nx * nz) as usize);
    let mut valid = Vec::with_capacity((nx * nz) as usize);
    for r in rows {
        for c in columns.clone() {
            let x = (x0 + c as f32 * step).min(x_limit);
            let z = (z0 + r as f32 * step).min(z_limit);
            let h = query.height_at(x, z);
            valid.push(h.is_some());
            v.push(origin + Vec3::new(x, h.unwrap_or(0.0), z));
        }
    }
    let mut t = Vec::new();
    for r in 0..nz - 1 {
        for c in 0..nx - 1 {
            let i = r * nx + c;
            let quad = [i, i + 1, i + nx, i + nx + 1];
            if quad.iter().all(|&k| valid[k as usize]) {
                t.push([i, i + nx, i + 1]);
                t.push([i + 1, i + nx, i + nx + 1]);
            }
        }
    }
    let mut chunk = Chunk::default();
    chunk.add_surface(&v, &t);
    tree_obstacles(world, &live, layout, &query, origin, part, &mut chunk);
    (!chunk.triangles.is_empty()).then_some(chunk)
}

/// The trees stored in a terrain's tiles (painted or scattered, Phase 51e) whose foliage layer
/// has a collider, as solid prisms standing on the ground, so the navmesh goes around them.
fn tree_obstacles(
    world: &World,
    live: &LiveTiles<'_>,
    layout: ackee_terrain::TerrainLayout,
    query: &ackee_terrain::TerrainQuery<'_, LiveTiles<'_>>,
    origin: Vec3,
    (x0, z0, x1, z1): (f32, f32, f32, f32),
    chunk: &mut Chunk,
) {
    let asset = live.asset;
    if asset.manifest.trees.is_empty() {
        return;
    }
    let root = world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    let foliage = crate::terrain_foliage::load_foliage_layers(&asset.manifest, &root);
    let [width, depth] = layout.extent();
    let cell = layout.cell_size();
    let tile = cell * ackee_terrain::CELL_RESOLUTION as f32;
    for (tx, tz) in asset.manifest.tile_coords() {
        let (left, near) = (
            -width * 0.5 + tx as f32 * tile,
            -depth * 0.5 + tz as f32 * tile,
        );
        if left > x1 || left + tile < x0 || near > z1 || near + tile < z0 {
            continue;
        }
        let Some(data) = ackee_terrain::TileSource::tile(live, tx, tz) else {
            continue;
        };
        for tree in data.trees() {
            let Some(Some(layer)) = foliage.trees.get(usize::from(tree.layer)) else {
                continue;
            };
            let Some(collider) = layer.collider else {
                continue;
            };
            let x = -width * 0.5 + tx as f32 * tile + tree.column * cell;
            let z = -depth * 0.5 + tz as f32 * tile + tree.row * cell;
            if x < x0 || x > x1 || z < z0 || z > z1 {
                continue;
            }
            let Some(ground) = query.height_at(x, z) else {
                continue;
            };
            let radius = collider.radius * tree.scale;
            let (mut v, t) = frustum(radius, -0.5, radius, collider.height * tree.scale);
            let base = origin + Vec3::new(x, ground, z);
            v.iter_mut().for_each(|p| *p += base);
            chunk.add_solid(&v, &t);
        }
    }
}

/// Everything the bake reads, collected from the world: the static colliders and terrain as
/// triangles, the `nav_area` boxes and the `nav_link`s. The order does not depend on the order
/// entities were spawned in, so two worlds holding the same scene collect the same input.
pub fn collect_input(world: &mut World, desc: &NavigationDesc) -> NavInput {
    collect_input_in(world, desc, None)
}

/// [`collect_input`], with only the triangles that reach into `reach` (a rebuild's ground,
/// [`ackee_nav::NavWorld::requests_reach`]) and in the order the whole input would have them,
/// so what a rebuild bakes from it is what it would bake from the whole. The areas and links
/// are all there.
pub fn collect_input_in(
    world: &mut World,
    desc: &NavigationDesc,
    reach: Option<(Vec3, Vec3)>,
) -> NavInput {
    let explicit = desc.bounds.map(|b| {
        (
            Vec3::from(b.min).min(Vec3::from(b.max)),
            Vec3::from(b.min).max(Vec3::from(b.max)),
        )
    });
    let colliders: Vec<(Entity, ShapeDesc)> = world
        .query_ref::<(Entity, &Collider)>()
        .filter(|(_, c)| !c.0.sensor)
        .filter(|(_, c)| desc.layers.is_empty() || desc.layers.contains(&c.0.layer))
        .map(|(e, c)| (e, c.0.shape.clone()))
        .collect();
    // The chunks, made again only where what makes them changed, in the order collected.
    let mut cache = world.remove_resource::<NavChunkCache>().unwrap_or_default();
    let mut order: Vec<u64> = Vec::new();
    let mut take = |world: &mut World,
                    cache: &mut NavChunkCache,
                    entity: Entity,
                    made_from: String,
                    make: &dyn Fn(&mut World) -> Option<Chunk>| {
        let id = entity.to_bits();
        if cache.0.get(&id).is_none_or(|c| c.made_from != made_from) {
            let chunk = make(world).map(|c| (c.key(), c.bounds(), c));
            cache.0.insert(
                id,
                CachedChunk {
                    made_from,
                    chunk: chunk.map(|(key, bounds, c)| (key, c, bounds)),
                },
            );
        }
        order.push(id);
    };
    for (entity, shape) in colliders {
        if !is_static(world, entity) {
            continue;
        }
        // A runtime mesh is another mesh when it is dressed again.
        let dressed = world
            .get::<ackee_script_host::RuntimeMeshOf>(entity)
            .and_then(|worn| worn.dressed);
        let made_from = format!("{:?} {shape:?} {dressed:?}", world_transform(world, entity));
        take(
            world,
            &mut cache,
            entity,
            made_from,
            &|world: &mut World| collider_chunk(world, entity, &shape),
        );
    }
    let terrains: Vec<Entity> = world
        .query_ref::<(Entity, &ackee_terrain::Terrain)>()
        .map(|(e, _)| e)
        .collect();
    // Ground the game changed is read again each time, and only as much as is asked for.
    let mut edited: Vec<(u64, Chunk, (Vec3, Vec3))> = Vec::new();
    for entity in terrains {
        if is_edited(world, entity) {
            let chunk = terrain_chunk(world, entity, explicit, reach);
            edited.extend(
                chunk
                    .map(|c| (c.key(), c.bounds(), c))
                    .map(|(k, b, c)| (k, c, b)),
            );
            continue;
        }
        let made_from = format!(
            "{:?} {:?} {explicit:?}",
            world.get::<ackee_terrain::Terrain>(entity),
            world_transform(world, entity)
        );
        take(
            world,
            &mut cache,
            entity,
            made_from,
            &|world: &mut World| terrain_chunk(world, entity, explicit, None),
        );
    }
    // What no longer stands is let go.
    let kept: std::collections::HashSet<u64> = order.iter().copied().collect();
    cache.0.retain(|id, _| kept.contains(id));
    let overlaps = |(lo, hi): (Vec3, Vec3), (min, max): (Vec3, Vec3)| {
        hi.x >= min.x
            && lo.x <= max.x
            && hi.y >= min.y
            && lo.y <= max.y
            && hi.z >= min.z
            && lo.z <= max.z
    };
    let mut keyed: Vec<(u64, &Chunk, (Vec3, Vec3))> = order
        .iter()
        .filter_map(|id| cache.0.get(id).and_then(|c| c.chunk.as_ref()))
        .chain(&edited)
        .map(|(key, chunk, bounds)| (*key, chunk, *bounds))
        // Outside explicit bounds a chunk only costs time.
        .filter(|(_, _, bounds)| explicit.is_none_or(|b| overlaps(*bounds, b)))
        .collect();
    keyed.sort_by_key(|(k, ..)| *k);
    let mut input = NavInput::default();
    let mut add = |chunk: &Chunk| {
        let base = input.vertices.len() as u32;
        input.vertices.extend_from_slice(&chunk.vertices);
        input.triangles.extend(
            chunk
                .triangles
                .iter()
                .map(|t| [t[0] + base, t[1] + base, t[2] + base]),
        );
        input.areas.extend_from_slice(&chunk.areas);
    };
    for (_, chunk, bounds) in keyed {
        match reach {
            // A rebuild's ground: the chunks that reach into it, and of a chunk that reaches
            // out of it (the terrain) only its triangles that reach in.
            Some(reach) if !overlaps(bounds, reach) => {}
            Some((min, max))
                if bounds.0.x < min.x
                    || bounds.0.z < min.z
                    || bounds.1.x > max.x
                    || bounds.1.z > max.z =>
            {
                add(&chunk.within(min, max));
            }
            _ => add(chunk),
        }
    }
    world.insert_resource(cache);

    let names = area_names(desc);
    let mut volumes: Vec<AreaVolume> = Vec::new();
    let areas: Vec<(Entity, NavAreaDesc)> = world
        .query_ref::<(Entity, &NavArea)>()
        .map(|(e, a)| (e, a.0.clone()))
        .collect();
    for (entity, area) in areas {
        let Some(transform) = world_transform(world, entity) else {
            continue;
        };
        let Some(id) = area_id(&names, &area.area) else {
            ackee_core::log::warn!(area = %area.area, "a nav_area names an area the scene does not have");
            continue;
        };
        volumes.push(AreaVolume {
            center: transform.translation,
            rotation: transform.rotation,
            half_extents: Vec3::from(area.size) * transform.scale.abs() * 0.5,
            area: id,
        });
    }
    // Water bodies paint the scene's `water` area, when it has one (Phase 52a).
    if let Some(id) = names.iter().position(|n| n == "water") {
        volumes.extend(crate::water::nav_volumes(world, id as u8));
    }
    // Later volumes paint over earlier ones, so their order matters: by position, then size.
    volumes.sort_by(|a, b| {
        let key = |v: &AreaVolume| {
            [
                v.center.x,
                v.center.y,
                v.center.z,
                v.half_extents.x,
                v.half_extents.y,
                v.half_extents.z,
            ]
            .map(f32::to_bits)
        };
        key(a).cmp(&key(b)).then(a.area.cmp(&b.area))
    });
    input.volumes = volumes;

    let agent_names: Vec<&str> = desc.agents.iter().map(|a| a.name.as_str()).collect();
    let links: Vec<(Entity, NavLinkDesc)> = world
        .query_ref::<(Entity, &NavLink)>()
        .map(|(e, l)| (e, l.0.clone()))
        .collect();
    for (entity, link) in links {
        let Some(transform) = world_transform(world, entity) else {
            continue;
        };
        let end =
            transform.translation + transform.rotation * (Vec3::from(link.end) * transform.scale);
        let mut agents = if link.agents.is_empty() { u64::MAX } else { 0 };
        for name in &link.agents {
            match agent_names.iter().position(|a| a == name) {
                Some(i) if i < 64 => agents |= 1 << i,
                _ => {
                    ackee_core::log::warn!(agent = %name, "a nav_link names an agent type the scene does not have")
                }
            }
        }
        let area = area_id(&names, &link.area).unwrap_or(AREA_WALKABLE);
        input.links.push(LinkDesc {
            start: transform.translation,
            end,
            radius: link.radius.max(0.05),
            bidirectional: link.bidirectional,
            kind: link_kind(link.kind),
            area,
            cost: link.cost.max(0.0),
            agents,
            id: entity.to_bits(),
            enabled: link.enabled,
        });
    }
    input.links.sort_by_key(|l| l.id);
    input
}

/// The world moved by `-delta`: the scene's bounds, by which a rebuild reads the ground, with it.
pub(crate) fn shift_bounds(desc: &mut NavigationDesc, delta: Vec3) {
    if let Some(bounds) = &mut desc.bounds {
        bounds.min = (Vec3::from(bounds.min) - delta).into();
        bounds.max = (Vec3::from(bounds.max) - delta).into();
    }
}

/// Collects the world's input and bakes every agent type.
pub fn bake_world(world: &mut World, desc: &NavigationDesc) -> (NavInput, NavData) {
    let input = collect_input(world, desc);
    let settings = bake_settings(desc, &input);
    let data = ackee_nav::bake(&input, &settings, &agent_types(desc));
    (input, data)
}

/// Builds the scene's navigation after it is spawned, from the cooked `nav_file` when that is
/// current, and removes any when the scene has no navigation section.
pub fn build_navigation(world: &mut World, desc: Option<&NavigationDesc>, nav_file: Option<&Path>) {
    let Some(desc) = desc else {
        world.remove_resource::<NavWorld>();
        world.remove_resource::<NavigationSettings>();
        world.remove_resource::<NavLoadInfo>();
        crate::nav_follow::start(world);
        return;
    };
    if world.resource::<DeferNavigation>().is_some() {
        return;
    }
    let started = std::time::Instant::now();
    // A save of a world whose origin has moved has everything from there but the scene's bounds.
    let mut local = desc.clone();
    if let Some(origin) = world.resource::<ackee_scene::world_origin::WorldOrigin>() {
        shift_bounds(&mut local, -origin.local([0.0; 3]));
    }
    let desc = &local;
    let input = collect_input(world, desc);
    let settings = bake_settings(desc, &input);
    let agents = agent_types(desc);
    let hash = ackee_nav::input_hash(&input, &settings, &agents);
    let cooked = nav_file.and_then(|path| {
        let bytes = ackee_vfs::read(path).ok()?;
        match ackee_nav::format::read(&bytes) {
            Ok(data) if data.input_hash == hash => Some(data),
            Ok(_) => {
                ackee_core::log::info!(file = %path.display(), "the cooked navigation is stale; baking");
                None
            }
            Err(error) => {
                ackee_core::log::warn!(%error, file = %path.display(), "cannot read the cooked navigation; baking");
                None
            }
        }
    });
    let (data, origin) = match cooked {
        Some(mut data) => {
            data.connect(&input);
            (data, NavOrigin::Cooked)
        }
        None => (
            ackee_nav::bake(&input, &settings, &agents),
            NavOrigin::Baked,
        ),
    };
    let millis = started.elapsed().as_secs_f64() * 1000.0;
    ackee_core::log::info!(
        agents = agents.len(),
        origin = ?origin,
        millis = format!("{millis:.1}"),
        "navigation ready"
    );
    world.insert_resource(NavWorld::new(data, filters(desc), area_names(desc)));
    world.insert_resource(NavigationSettings(desc.clone()));
    world.insert_resource(NavLoadInfo { origin, millis });
    crate::nav_follow::start(world);
}

/// Serves the rebuilds gameplay asked for this frame. Runs in `PostUpdate`, after the frame's
/// despawns, so a gate despawned and a rebuild asked for in the same frame see the gate gone.
pub fn serve_rebuilds(world: &mut World) -> usize {
    let pending = world
        .resource::<NavWorld>()
        .is_some_and(|nav| !nav.requests.is_empty());
    if !pending {
        return 0;
    }
    let Some(desc) = world.resource::<NavigationSettings>().map(|s| s.0.clone()) else {
        return 0;
    };
    // Only the ground the requests read: a rebuild is a few tiles of a map of hundreds.
    let reach = world
        .resource::<NavWorld>()
        .and_then(NavWorld::requests_reach);
    let input = {
        let _scope = ackee_core::profile::scope("nav rebuild input");
        collect_input_in(world, &desc, reach)
    };
    let _scope = ackee_core::profile::scope("nav rebuild");
    let nav = world.resource_mut::<NavWorld>().expect("checked above");
    nav.serve_requests(&input)
}

/// Area colours for the overlay, by id (walkable green, then a wheel of hues).
pub fn area_colour(area: u8) -> [f32; 4] {
    const WHEEL: [[f32; 3]; 8] = [
        [0.2, 0.55, 1.0],
        [1.0, 0.6, 0.1],
        [0.9, 0.2, 0.3],
        [0.7, 0.3, 1.0],
        [0.1, 0.9, 0.9],
        [1.0, 0.9, 0.2],
        [0.6, 0.4, 0.2],
        [1.0, 0.4, 0.8],
    ];
    match area {
        AREA_NULL => [0.3, 0.3, 0.3, 1.0],
        AREA_WALKABLE => [0.25, 0.9, 0.35, 1.0],
        a => {
            let c = WHEEL[(a as usize - 2) % WHEEL.len()];
            [c[0], c[1], c[2], 1.0]
        }
    }
}

/// The overlay's lines for one agent type: polygon edges tinted by area (a little above the
/// floor so they are not hidden by it), links as arcs, and the path between `path`'s points.
pub fn debug_lines(
    nav: &NavWorld,
    agent: usize,
    path: Option<(Vec3, Vec3)>,
) -> Vec<(Vec3, Vec3, [f32; 4])> {
    let mut out = Vec::new();
    let lift = Vec3::Y * 0.05;
    match nav.data.navs.get(agent) {
        Some(AgentNav::Walk(mesh)) => {
            for tile in &mesh.tiles {
                for (p, poly) in tile.polys.iter().enumerate() {
                    let colour = area_colour(poly.area);
                    let c: Vec<Vec3> = tile.poly_verts(p).collect();
                    for i in 0..c.len() {
                        let boundary = poly.neis[i] == 0;
                        let mut col = colour;
                        if !boundary {
                            col[3] = 0.35;
                        }
                        out.push((c[i] + lift, c[(i + 1) % c.len()] + lift, col));
                    }
                }
            }
            for link in &mesh.links {
                let colour = if link.enabled {
                    [1.0, 0.85, 0.2, 1.0]
                } else {
                    [0.5, 0.5, 0.5, 1.0]
                };
                let mid = (link.start + link.end) * 0.5
                    + Vec3::Y * ((link.end - link.start).length() * 0.25 + 0.3);
                let mut prev = link.start;
                for k in 1..=8 {
                    let t = k as f32 / 8.0;
                    let a = link.start.lerp(mid, t);
                    let b = mid.lerp(link.end, t);
                    let p = a.lerp(b, t);
                    out.push((prev, p, colour));
                    prev = p;
                }
            }
        }
        Some(AgentNav::Fly(grid)) => {
            // The grid's outline only: the cells are too many to draw.
            let min = grid.origin;
            let max = grid.origin + grid.dims.as_vec3() * grid.cell;
            let corners = [
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(min.x, min.y, max.z),
            ];
            for i in 0..4 {
                let (a, b) = (corners[i], corners[(i + 1) % 4]);
                out.push((a, b, [0.6, 0.8, 1.0, 1.0]));
                out.push((
                    a + Vec3::Y * (max.y - min.y),
                    b + Vec3::Y * (max.y - min.y),
                    [0.6, 0.8, 1.0, 1.0],
                ));
            }
        }
        None => {}
    }
    if let Some((from, to)) = path
        && let Some(found) = nav.find_path(agent, from, to)
    {
        let colour = if found.partial {
            [1.0, 0.3, 0.2, 1.0]
        } else {
            [1.0, 1.0, 1.0, 1.0]
        };
        for w in found.points.windows(2) {
            out.push((w[0].pos + lift * 2.0, w[1].pos + lift * 2.0, colour));
        }
    }
    out
}

/// Queues the navigation overlay with the renderer while [`NavDebugDraw`] is enabled.
pub fn draw_navigation_debug(world: &mut World) -> usize {
    let Some(settings) = world
        .resource::<NavDebugDraw>()
        .cloned()
        .filter(|s| s.enabled)
    else {
        return 0;
    };
    let Some(nav) = world.resource::<NavWorld>() else {
        return 0;
    };
    let lines = debug_lines(nav, settings.agent, settings.path);
    let count = lines.len();
    if let Some(renderer) = world.resource_mut::<ackee_render::Renderer>() {
        renderer.draw_debug_lines(lines.into_iter().map(|(from, to, color)| {
            ackee_render::DebugLine {
                from,
                to,
                color,
                on_top: false,
            }
        }));
    }
    count
}
