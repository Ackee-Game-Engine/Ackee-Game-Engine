//! ABI 1.61 engine functions (ADR 0161): water that fills ground, rises, drains and is changed
//! while the game runs.
//!
//! A body of water is an entity, whether a scene placed it or [`water_fill`] poured it, and
//! wears [`WaterBodyData`], a query term. What a level reaches, and how it gets there, is
//! [`ackee_water::pool`]; this module gives it the terrain, moves it with the fixed step and
//! shows it: each level surface of a pool is a `WaterBodyComponent` like any other, so physics,
//! drawing, sound and the ABI 1.35 queries need to know nothing new. The pool's own surface is on
//! the body's entity, and a hollow still filling is on one of its own ([`SheetOf`]).
//!
//! The rule `water.fill` ([`update_water_bodies`]) does the moving.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ackee_abi_core::OptOut;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::WaterBodyComponent;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::world_edits::{PlacedWaterDesc, PouredWaterDesc, WaterLookDesc, runs_of};
use ackee_script_api::*;
use ackee_terrain::{CELL_RESOLUTION, Terrain, TerrainLayout, TerrainStream, TileData, TileRect};
use ackee_water::pool::{Corner, Ground, Land, Pool};
use ackee_water::{BedGrid, DryMask, Inflow, Shape, Shared, WaterBody};

use crate::api::HostState;
use crate::api_terraform::MAX_PATH_POINTS;
use crate::{from_abi_entity, to_abi_entity};

/// The most inflows a body takes.
const MAX_INFLOWS: usize = 16;
/// Corners surveyed a tick, at most, on average: how soon a large body follows the ground again.
const SURVEY_RATE: usize = 65_536;
/// Ticks between measures of a moving body's area.
const MEASURE_EVERY: u32 = 15;

/// A body of water's runtime values: the query term `"WaterBody"` ([`AckeeWaterBodyData`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WaterBodyData {
    pub level: f32,
    pub target: f32,
    pub rate: f32,
    pub area: f32,
    pub color: [f32; 3],
    pub clarity: f32,
}

impl Component for WaterBodyData {}

const _: () = {
    assert!(size_of::<WaterBodyData>() == size_of::<AckeeWaterBodyData>());
    assert!(
        std::mem::offset_of!(WaterBodyData, clarity)
            == std::mem::offset_of!(AckeeWaterBodyData, clarity)
    );
};

/// On the entity of a hollow still filling: whose water it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SheetOf(pub Entity);

impl Component for SheetOf {}

/// Water poured onto a terrain.
#[derive(Debug)]
struct Poured {
    terrain: Entity,
    /// Counts up with each body poured.
    born: u64,
    pool: Pool,
    /// The body's entity from the terrain's corner (0, 0), in metres.
    offset: [f32; 2],
    cell: f32,
    /// The bed last shown.
    shown: Option<Shared<BedGrid>>,
    sheets: BTreeMap<u32, (Entity, Shared<BedGrid>)>,
    /// The ground or the sea beside it changed.
    stale: bool,
    /// Ticks before it may be surveyed again.
    wait: u32,
}

/// How a body is moving.
#[derive(Debug)]
struct Standing {
    entity: Entity,
    /// Its data as last written here; the component's own differs when a system wrote it.
    data: WaterBodyData,
    /// The level it is on its way to, and how fast, for a body of a scene's.
    wanted: f32,
    rate: f32,
    removing: bool,
    poured: Option<Poured>,
    /// Ticks since its area was measured.
    measured: u32,
}

/// The world's bodies of water by entity (a resource, made with the first).
#[derive(Debug, Default)]
pub struct WaterBodies {
    by: BTreeMap<u64, Standing>,
    poured: u64,
}

/// A tile, and whether it has holes: asked for every corner, and a look at the whole tile.
type Known = (Arc<TileData>, bool);

/// A terrain as a pool sees it, with the water that is always there.
struct TerrainLand<'a> {
    stream: &'a TerrainStream,
    layout: TerrainLayout,
    scale: f32,
    tiles: HashMap<(u32, u32), Option<Known>>,
    last: Option<((u32, u32), Known)>,
    /// Each body, where it is from the terrain.
    seas: &'a [(Vec3, WaterBody)],
}

impl<'a> TerrainLand<'a> {
    fn new(stream: &'a TerrainStream, seas: &'a [(Vec3, WaterBody)]) -> Self {
        let layout = *stream.0.layout();
        Self {
            stream,
            layout,
            scale: layout.height_scale / f32::from(u16::MAX),
            tiles: HashMap::new(),
            last: None,
            seas,
        }
    }

    fn tile(&mut self, at: (u32, u32)) -> Option<(&TileData, bool)> {
        if self.last.as_ref().is_none_or(|(tile, _)| *tile != at) {
            let stream = &self.stream.0;
            let tile = self.tiles.entry(at).or_insert_with(|| {
                let tile = stream.tile_wherever(at.0, at.1)?;
                let holes = tile.has_holes();
                Some((tile, holes))
            });
            self.last = Some((at, tile.clone()?));
        }
        self.last
            .as_ref()
            .map(|(_, (data, holes))| (&**data, *holes))
    }

    fn is_hole(&mut self, x: i32, z: i32) -> bool {
        let (Ok(x), Ok(z)) = (u32::try_from(x), u32::try_from(z)) else {
            return false;
        };
        let (tx, tz) = (x / CELL_RESOLUTION, z / CELL_RESOLUTION);
        tx < self.layout.tiles.0
            && tz < self.layout.tiles.1
            && self.tile((tx, tz)).is_some_and(|(tile, holes)| {
                holes && tile.is_hole(x % CELL_RESOLUTION, z % CELL_RESOLUTION)
            })
    }

    /// A corner in the terrain's space.
    fn place(&self, (x, z): Corner) -> [f32; 2] {
        let [width, depth] = self.layout.extent();
        let cell = self.cell();
        [x as f32 * cell - width * 0.5, z as f32 * cell - depth * 0.5]
    }

    /// The lowest corner of the cell under a point of the terrain's space.
    fn lowest(&mut self, x: f64, z: f64) -> Option<Corner> {
        let [width, depth] = self.layout.extent().map(f64::from);
        let cell = f64::from(self.cell());
        let (x, z) = (
            ((x + width / 2.0) / cell).floor() as i32,
            ((z + depth / 2.0) / cell).floor() as i32,
        );
        if self.is_hole(x, z) {
            return None;
        }
        [(0, 0), (1, 0), (0, 1), (1, 1)]
            .iter()
            .filter_map(|(dx, dz)| {
                let at = (x + dx, z + dz);
                match self.ground(at) {
                    Ground::At(height) => Some((at, height)),
                    _ => None,
                }
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(at, _)| at)
    }
}

impl Land for TerrainLand<'_> {
    fn ground(&mut self, at: Corner) -> Ground {
        let (Ok(x), Ok(z)) = (u32::try_from(at.0), u32::try_from(at.1)) else {
            return Ground::Wall;
        };
        let (tiles_x, tiles_z) = self.layout.tiles;
        if x > tiles_x * CELL_RESOLUTION || z > tiles_z * CELL_RESOLUTION {
            return Ground::Wall;
        }
        let tile = (
            (x / CELL_RESOLUTION).min(tiles_x - 1),
            (z / CELL_RESOLUTION).min(tiles_z - 1),
        );
        let (c, r) = (x - tile.0 * CELL_RESOLUTION, z - tile.1 * CELL_RESOLUTION);
        let Some((data, holes)) = self.tile(tile) else {
            return Ground::Wall;
        };
        let height = data.height(c, r);
        let inside = (1..CELL_RESOLUTION).contains(&c) && (1..CELL_RESOLUTION).contains(&r);
        if (holes || !inside)
            && [(0, 0), (-1, 0), (0, -1), (-1, -1)]
                .iter()
                .any(|(dx, dz)| self.is_hole(at.0 + dx, at.1 + dz))
        {
            return Ground::Wall;
        }
        let ground = f32::from(height) * self.scale;
        let [px, pz] = self.place(at);
        let sea = self
            .seas
            .iter()
            .filter_map(|(origin, body)| {
                let (lx, lz) = (px - origin.x, pz - origin.z);
                let level = match body.edge(lx, lz) {
                    None => body.level,
                    Some((d, level)) if d >= 0.0 => level,
                    Some(_) => return None,
                };
                (origin.y + level > ground).then_some(origin.y + level)
            })
            .fold(f32::NEG_INFINITY, f32::max);
        match sea > f32::NEG_INFINITY {
            true => Ground::Sea(sea),
            false => Ground::At(ground),
        }
    }

    fn cell(&self) -> f32 {
        self.layout.cell_size()
    }
}

fn origin_of(world: &World, entity: Entity) -> Option<Vec3> {
    world_transform(world, entity).map(|t| t.translation)
}

/// Every body but the poured ones, where it is from `terrain`.
fn seas(world: &World, bodies: &WaterBodies, terrain: Vec3) -> Vec<(Vec3, WaterBody)> {
    let mut all: Vec<(Entity, WaterBody)> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .filter(|(entity, _)| {
            !world.has::<SheetOf>(*entity)
                && bodies
                    .by
                    .get(&entity.to_bits())
                    .is_none_or(|s| s.poured.is_none())
        })
        .map(|(entity, water)| (entity, water.body.clone()))
        .collect();
    all.sort_by_key(|(entity, _)| entity.to_bits());
    all.into_iter()
        .filter_map(|(entity, body)| Some((origin_of(world, entity)? - terrain, body)))
        .collect()
}

/// Runs `with` on the world's bodies, out of the world meanwhile.
fn with_bodies<T>(world: &mut World, with: impl FnOnce(&mut World, &mut WaterBodies) -> T) -> T {
    let mut bodies = world.remove_resource::<WaterBodies>().unwrap_or_default();
    let out = with(world, &mut bodies);
    world.insert_resource(bodies);
    out
}

/// Runs `with` on a poured body and the ground it lies on.
fn on_land<T>(
    world: &World,
    bodies: &mut WaterBodies,
    key: u64,
    with: impl FnOnce(&mut Poured, &mut TerrainLand<'_>) -> T,
) -> Option<T> {
    let terrain = bodies.by.get(&key)?.poured.as_ref()?.terrain;
    let seas = seas(world, bodies, origin_of(world, terrain)?);
    let stream = world.get::<TerrainStream>(terrain)?;
    let mut land = TerrainLand::new(stream, &seas);
    Some(with(bodies.by.get_mut(&key)?.poured.as_mut()?, &mut land))
}

/// Water as a game gets it where it asks for no look: a clear lake's, and still.
fn still_water() -> WaterBody {
    WaterBody {
        waves: None,
        ..ackee_water::presets::preset("calm_lake", Shape::Ocean).expect("a preset")
    }
}

/// A pool's bed in the space of the body's entity.
fn bed_from(bed: &Shared<BedGrid>, offset: [f32; 2], cell: f32) -> Shape {
    Shape::Basin(
        BedGrid {
            min: [0, 1].map(|a| bed.min[a] * cell - offset[a]),
            cell,
            ..BedGrid::clone(bed)
        }
        .into(),
    )
}

fn deepest(bed: &BedGrid, level: f32) -> f32 {
    let floor = bed.bed.iter().copied().fold(f32::INFINITY, f32::min);
    (level - floor).clamp(0.5, 1000.0)
}

impl Standing {
    fn of(entity: Entity, origin: Vec3, body: &WaterBody) -> Self {
        let (color, clarity) = body.look();
        let level = origin.y + body.level;
        Self {
            entity,
            data: WaterBodyData {
                level,
                target: level,
                rate: 0.0,
                area: 0.0,
                color,
                clarity,
            },
            wanted: body.level,
            rate: 0.0,
            removing: false,
            poured: None,
            measured: MEASURE_EVERY,
        }
    }
}

/// Makes the entity of water just poured, as `like` but for its shape.
fn pour(
    world: &mut World,
    bodies: &mut WaterBodies,
    terrain: Entity,
    pool: Pool,
    like: WaterBody,
) -> Option<Entity> {
    let origin = origin_of(world, terrain)?;
    let layout = *world.get::<TerrainStream>(terrain)?.0.layout();
    let cell = layout.cell_size();
    let [width, depth] = layout.extent();
    let (x, z) = pool.source();
    let offset = [x as f32 * cell, z as f32 * cell];
    let at = origin + Vec3::new(offset[0] - width * 0.5, 0.0, offset[1] - depth * 0.5);
    let body = WaterBody {
        level: pool.level(),
        ..like
    };
    let mut standing = Standing::of(terrain, origin, &body);
    let entity = world.spawn_bundle((
        ackee_scene::Transform::from_translation(at),
        ackee_scene::Name("Water".into()),
        WaterBodyComponent {
            asset: String::new(),
            body,
        },
        standing.data,
    ));
    standing.entity = entity;
    // Measured as it is first shown: water there at once never moves to be.
    standing.measured = MEASURE_EVERY - 1;
    bodies.poured += 1;
    standing.poured = Some(Poured {
        terrain,
        born: bodies.poured,
        pool,
        offset,
        cell,
        shown: None,
        sheets: BTreeMap::new(),
        stale: false,
        wait: 0,
    });
    bodies.by.insert(entity.to_bits(), standing);
    show(world, bodies, entity.to_bits());
    Some(entity)
}

/// Puts a body's state on its entity, and its filling hollows on theirs.
fn show(world: &mut World, bodies: &mut WaterBodies, key: u64) {
    let Some(standing) = bodies.by.get_mut(&key) else {
        return;
    };
    let entity = standing.entity;
    let Some(origin) = origin_of(world, entity) else {
        return;
    };
    let moving = match &mut standing.poured {
        Some(poured) => show_poured(world, entity, poured),
        None => false,
    };
    let Some(component) = world.get::<WaterBodyComponent>(entity) else {
        return;
    };
    let (color, clarity) = component.body.look();
    standing.measured += 1;
    let level = component.body.level;
    let mut data = WaterBodyData {
        level: origin.y + level,
        target: origin.y + standing.wanted,
        rate: standing.rate,
        area: standing.data.area,
        // A colour given comes back as it was, not as it comes out of the light's numbers.
        color: near(standing.data.color, color),
        clarity: near([standing.data.clarity], [clarity])[0],
    };
    if let Some(poured) = &standing.poured {
        data.target = origin.y + poured.pool.goal();
        data.rate = poured.pool.rate();
        let settled = !moving && standing.data.level != data.level;
        if standing.measured >= MEASURE_EVERY && (moving || standing.measured == MEASURE_EVERY)
            || settled
        {
            data.area = poured.pool.area(poured.cell);
            standing.measured = match moving {
                true => 0,
                false => MEASURE_EVERY,
            };
        }
    }
    standing.data = data;
    match world.get_mut::<WaterBodyData>(entity) {
        Some(slot) if *slot != data => *slot = data,
        Some(_) => {}
        None => {
            let _ = world.insert(entity, data);
        }
    }
}

/// `old` where `new` is the same but for rounding.
fn near<const N: usize>(old: [f32; N], new: [f32; N]) -> [f32; N] {
    let same = old
        .iter()
        .zip(&new)
        .all(|(a, b)| (a - b).abs() <= 1e-3 * b.abs().max(1.0));
    if same { old } else { new }
}

/// A poured body's surfaces. Whether any is still moving.
fn show_poured(world: &mut World, entity: Entity, poured: &mut Poured) -> bool {
    let mut look = None;
    for sheet in poured.pool.sheets() {
        if sheet.id == 0 {
            let changed = poured.shown.as_ref().is_none_or(|s| !s.is(&sheet.bed));
            let Some(component) = world.get::<WaterBodyComponent>(entity) else {
                return false;
            };
            if changed || component.body.level != sheet.level {
                let shape = changed.then(|| bed_from(&sheet.bed, poured.offset, poured.cell));
                if let Some(component) = world.get_mut::<WaterBodyComponent>(entity) {
                    component.body.level = sheet.level;
                    if let Some(shape) = shape {
                        component.body.depth = deepest(&sheet.bed, poured.pool.goal());
                        component.body.shape = shape;
                    }
                }
                poured.shown = Some(sheet.bed);
            }
            look = world
                .get::<WaterBodyComponent>(entity)
                .map(|c| (c.body.clone(), world_transform(world, entity)));
            continue;
        }
        let Some((body, Some(transform))) = &look else {
            continue;
        };
        let as_now = |bed: &Shared<BedGrid>, was: Option<&WaterBody>| WaterBody {
            shape: match was {
                Some(was) => was.shape.clone(),
                None => bed_from(bed, poured.offset, poured.cell),
            },
            level: sheet.level,
            inflows: Vec::new(),
            ..body.clone()
        };
        let known = poured.sheets.get(&sheet.id).copied_sheet();
        match known.filter(|(sheet, _)| world.is_alive(*sheet)) {
            Some((shown, bed)) => {
                if let Some(component) = world.get_mut::<WaterBodyComponent>(shown) {
                    let was = bed.is(&sheet.bed).then_some(&component.body);
                    component.body = as_now(&sheet.bed, was);
                }
                poured.sheets.insert(sheet.id, (shown, sheet.bed));
            }
            None => {
                let body = as_now(&sheet.bed, None);
                let shown = world.spawn_bundle((
                    *transform,
                    ackee_scene::Name("Water filling".into()),
                    WaterBodyComponent {
                        asset: String::new(),
                        body,
                    },
                    SheetOf(entity),
                ));
                poured.sheets.insert(sheet.id, (shown, sheet.bed));
            }
        }
    }
    let now: Vec<u32> = poured.pool.sheets().iter().map(|s| s.id).collect();
    poured.sheets.retain(|id, (sheet, _)| {
        let kept = now.contains(id);
        if !kept {
            world.despawn(*sheet);
        }
        kept
    });
    poured.pool.moving()
}

trait CopiedSheet {
    fn copied_sheet(self) -> Option<(Entity, Shared<BedGrid>)>;
}

impl CopiedSheet for Option<&(Entity, Shared<BedGrid>)> {
    fn copied_sheet(self) -> Option<(Entity, Shared<BedGrid>)> {
        self.map(|(entity, bed)| (*entity, bed.clone()))
    }
}

/// Takes off the entities of hollows still filling.
fn clear_sheets(world: &mut World, standing: &Standing) {
    for (sheet, _) in standing.poured.iter().flat_map(|p| p.sheets.values()) {
        world.despawn(*sheet);
    }
}

/// The body whose water is over a world point, the highest of them.
fn body_at(world: &World, x: f32, z: f32) -> Option<Entity> {
    if !(x.is_finite() && z.is_finite()) {
        return None;
    }
    world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .filter_map(|(entity, water)| {
            let origin = origin_of(world, entity)?;
            let (lx, lz) = (x - origin.x, z - origin.z);
            let over = water.body.contains(lx, lz);
            over.then(|| (entity, origin.y + water.body.rest_level(lx, lz)))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.to_bits().cmp(&a.0.to_bits())))
        .map(|(entity, _)| world.get::<SheetOf>(entity).map_or(entity, |s| s.0))
}

pub(crate) fn water_body_at(_: &mut HostState, world: &mut World, x: f32, z: f32) -> AckeeEntity {
    body_at(world, x, z).map_or_else(AckeeEntity::default, to_abi_entity)
}

pub(crate) fn water_fill(
    state: &mut HostState,
    world: &mut World,
    point: AckeeVec3,
    level: f32,
    rate: f32,
) -> AckeeEntity {
    if ![point.x, point.z, level, rate]
        .iter()
        .all(|v| v.is_finite())
        || rate < 0.0
        || !crate::api_ground::may_edit(world, point.x, point.z)
    {
        return AckeeEntity::default();
    }
    // Water poured into poured water is more of it.
    if let Some(there) = body_at(world, point.x, point.z) {
        let poured = world
            .resource::<WaterBodies>()
            .and_then(|all| all.by.get(&there.to_bits()))
            .is_some_and(|s| s.poured.is_some());
        let there = to_abi_entity(there);
        if poured && water_set_level(state, world, there, level, rate) {
            return there;
        }
    }
    let terrains: Vec<Entity> = world
        .query_ref::<(Entity, &Terrain, &TerrainStream)>()
        .map(|(entity, _, _)| entity)
        .collect();
    with_bodies(world, |world, bodies| {
        for terrain in terrains {
            let Some(origin) = origin_of(world, terrain) else {
                continue;
            };
            let seas = seas(world, bodies, origin);
            let Some(stream) = world.get::<TerrainStream>(terrain) else {
                continue;
            };
            let mut land = TerrainLand::new(stream, &seas);
            let (x, z) = ackee_terrain::local_xz(point.x, point.z, origin);
            let Some(source) = land.lowest(x, z) else {
                continue;
            };
            let Some(pool) = Pool::new(&mut land, source, level - origin.y, rate) else {
                continue;
            };
            return pour(world, bodies, terrain, pool, still_water());
        }
        None
    })
    .map_or_else(AckeeEntity::default, to_abi_entity)
}

/// Sends a body to a level of its own space.
fn send(world: &World, bodies: &mut WaterBodies, key: u64, level: f32, rate: f32) -> bool {
    if let Some(sent) = on_land(world, bodies, key, |poured, land| {
        let sent = poured.pool.set_level(land, level, rate);
        if sent && rate == 0.0 {
            poured.pool.advance(0.0);
        }
        sent
    }) {
        return sent;
    }
    let Some(standing) = bodies.by.get_mut(&key) else {
        return false;
    };
    standing.wanted = level;
    standing.rate = rate;
    true
}

/// Knows a body a scene placed, from the first time it is asked about.
fn know(world: &World, bodies: &mut WaterBodies, entity: Entity) -> bool {
    if bodies.by.contains_key(&entity.to_bits()) {
        return true;
    }
    if world.has::<SheetOf>(entity) {
        return false;
    }
    let (Some(component), Some(origin)) = (
        world.get::<WaterBodyComponent>(entity),
        origin_of(world, entity),
    ) else {
        return false;
    };
    let standing = Standing::of(entity, origin, &component.body);
    bodies.by.insert(entity.to_bits(), standing);
    true
}

pub(crate) fn water_set_level(
    _: &mut HostState,
    world: &mut World,
    body: AckeeEntity,
    level: f32,
    rate: f32,
) -> bool {
    let entity = from_abi_entity(body);
    if !level.is_finite() || !rate.is_finite() || rate < 0.0 || slopes(world, entity) {
        return false;
    }
    let Some(origin) = origin_of(world, entity) else {
        return false;
    };
    with_bodies(world, |world, bodies| {
        if !know(world, bodies, entity) {
            return false;
        }
        let key = entity.to_bits();
        let sent = send(world, bodies, key, level - origin.y, rate);
        if sent && rate == 0.0 {
            settle(world, bodies, key);
            show(world, bodies, key);
        }
        sent
    })
}

/// A river, which has no one level.
fn slopes(world: &World, entity: Entity) -> bool {
    world
        .get::<WaterBodyComponent>(entity)
        .is_some_and(|water| matches!(water.body.shape, Shape::River { .. }))
}

/// Puts a scene's body at the level it is wanted at, and has the water beside it look again.
fn settle(world: &mut World, bodies: &mut WaterBodies, key: u64) {
    let Some(standing) = bodies.by.get(&key) else {
        return;
    };
    if standing.poured.is_some() {
        return;
    }
    if let Some(component) = world.get_mut::<WaterBodyComponent>(standing.entity) {
        component.body.level = standing.wanted;
    }
    mark_all(bodies);
}

fn mark_all(bodies: &mut WaterBodies) {
    for poured in bodies.by.values_mut().filter_map(|s| s.poured.as_mut()) {
        poured.stale = true;
    }
}

pub(crate) fn water_level_of(
    _: &mut HostState,
    world: &mut World,
    body: AckeeEntity,
    out: OptOut<'_, f32>,
) -> bool {
    let entity = from_abi_entity(body);
    let (Some(water), Some(origin)) = (
        world.get::<WaterBodyComponent>(entity),
        origin_of(world, entity),
    ) else {
        return false;
    };
    if matches!(water.body.shape, Shape::River { .. }) {
        return false;
    }
    out.set(origin.y + water.body.level);
    true
}

pub(crate) fn water_set_look(
    _: &mut HostState,
    world: &mut World,
    body: AckeeEntity,
    color: AckeeColor,
    clarity: f32,
) -> bool {
    let color = [color.r, color.g, color.b];
    if !color.iter().all(|c| c.is_finite()) || !clarity.is_finite() || clarity <= 0.0 {
        return false;
    }
    let Some(water) = world.get_mut::<WaterBodyComponent>(from_abi_entity(body)) else {
        return false;
    };
    water.body.set_look(color, clarity);
    true
}

pub(crate) fn water_add_inflow(
    _: &mut HostState,
    world: &mut World,
    body: AckeeEntity,
    point: AckeeVec3,
    direction: AckeeVec3,
    strength: f32,
    width: f32,
) -> bool {
    let entity = from_abi_entity(body);
    let heading = Vec3::new(direction.x, direction.y, direction.z);
    let finite = [point.x, point.y, point.z, strength, width]
        .iter()
        .all(|v| v.is_finite());
    if !finite || !heading.is_finite() || heading.length() < 1e-4 {
        return false;
    }
    let (Some(origin), true) = (origin_of(world, entity), strength > 0.0 && width > 0.0) else {
        return false;
    };
    let Some(water) = world.get_mut::<WaterBodyComponent>(entity) else {
        return false;
    };
    if water.body.inflows.len() >= MAX_INFLOWS {
        return false;
    }
    water.body.inflows.push(Inflow {
        point: (Vec3::new(point.x, point.y, point.z) - origin).to_array(),
        direction: heading.normalize().to_array(),
        speed: strength.min(50.0),
        width: width.min(200.0),
    });
    true
}

pub(crate) fn water_clear_inflows(_: &mut HostState, world: &mut World, body: AckeeEntity) -> bool {
    world
        .get_mut::<WaterBodyComponent>(from_abi_entity(body))
        .is_some_and(|water| !std::mem::take(&mut water.body.inflows).is_empty())
}

pub(crate) fn water_remove(
    state: &mut HostState,
    world: &mut World,
    body: AckeeEntity,
    rate: f32,
) -> bool {
    let entity = from_abi_entity(body);
    if !rate.is_finite() || rate < 0.0 {
        return false;
    }
    let known = with_bodies(world, |world, bodies| know(world, bodies, entity));
    if !known {
        return false;
    }
    if rate == 0.0 || slopes(world, entity) {
        with_bodies(world, |world, bodies| {
            if let Some(standing) = bodies.by.remove(&entity.to_bits()) {
                clear_sheets(world, &standing);
            }
            mark_all(bodies);
        });
        // Out of the water's own sight at once; the entity goes with the frame's despawns.
        world.remove::<WaterBodyComponent>(entity);
        world.remove::<WaterBodyData>(entity);
        let _ = crate::api::despawn(state, world, body);
        return true;
    }
    let Some(depth) = world
        .get::<WaterBodyComponent>(entity)
        .map(|water| water.body.level - water.body.depth)
    else {
        return false;
    };
    with_bodies(world, |world, bodies| {
        let key = entity.to_bits();
        let floor = bodies
            .by
            .get(&key)
            .and_then(|s| s.poured.as_ref())
            .map_or(depth, |p| p.pool.floor() - 0.1);
        let sent = send(world, bodies, key, floor, rate);
        if let Some(standing) = bodies.by.get_mut(&key) {
            standing.removing = sent;
        }
        sent
    })
}

pub(crate) fn water_keep_out(
    _: &mut HostState,
    world: &mut World,
    points: &[AckeeVec3],
    width: f32,
    on: bool,
) -> bool {
    if points.is_empty()
        || points.len() > MAX_PATH_POINTS
        || !width.is_finite()
        || width <= 0.0
        || points.iter().any(|p| !(p.x.is_finite() && p.z.is_finite()))
    {
        return false;
    }
    let oceans: Vec<(Entity, Vec3)> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .filter(|(_, water)| matches!(water.body.shape, Shape::Ocean))
        .map(|(entity, _)| entity)
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|entity| Some((entity, origin_of(world, entity)?)))
        .collect();
    let mut any = false;
    for (entity, origin) in oceans {
        let Some(water) = world.get_mut::<WaterBodyComponent>(entity) else {
            continue;
        };
        let path: Vec<[f32; 2]> = points
            .iter()
            .map(|p| [p.x - origin.x, p.z - origin.z])
            .collect();
        let mut mask = water
            .body
            .dry
            .as_deref()
            .map_or_else(DryMask::default, DryMask::clone);
        if mask.stroke(&path, width * 0.5, on) {
            water.body.dry = (!mask.is_empty()).then(|| mask.into());
            any = true;
        }
    }
    if any && let Some(bodies) = world.resource_mut::<WaterBodies>() {
        mark_all(bodies);
    }
    any
}

/// Has the water on a terrain follow ground that changed: the tiles and the rectangle of each.
pub fn water_ground_changed(
    world: &mut World,
    terrain: Entity,
    changed: &[((u32, u32), TileRect)],
) {
    let Some(bodies) = world.resource_mut::<WaterBodies>() else {
        return;
    };
    for poured in bodies.by.values_mut().filter_map(|s| s.poured.as_mut()) {
        if poured.terrain != terrain || poured.stale {
            continue;
        }
        let [x0, z0, x1, z1] = poured.pool.bounds();
        poured.stale = changed.iter().any(|((tx, tz), rect)| {
            let (x, z) = (
                (tx * CELL_RESOLUTION + rect.column) as i32,
                (tz * CELL_RESOLUTION + rect.row) as i32,
            );
            x <= x1 + 1
                && z <= z1 + 1
                && x + rect.width as i32 >= x0 - 1
                && z + rect.height as i32 >= z0 - 1
        });
    }
}

/// The rule `water.fill`: moves every body of water on by `dt` seconds, and has the poured ones
/// follow the ground.
pub fn update_water_bodies(world: &mut World, dt: f32) {
    let placed: Vec<Entity> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .map(|(entity, _)| entity)
        .collect();
    if placed.is_empty() && world.resource::<WaterBodies>().is_none() {
        return;
    }
    with_bodies(world, |world, bodies| {
        for entity in placed {
            know(world, bodies, entity);
        }
        let gone: Vec<u64> = bodies
            .by
            .iter()
            .filter(|(_, s)| !world.has::<WaterBodyComponent>(s.entity))
            .map(|(key, _)| *key)
            .collect();
        for key in gone {
            if let Some(standing) = bodies.by.remove(&key) {
                clear_sheets(world, &standing);
            }
            mark_all(bodies);
        }
        let keys: Vec<u64> = bodies.by.keys().copied().collect();
        for key in &keys {
            take_written(world, bodies, *key);
        }
        let mut reached = false;
        for key in &keys {
            reached |= follow_ground(world, bodies, *key);
        }
        for key in &keys {
            reached |= step(world, bodies, *key, dt);
        }
        if reached {
            take_in(world, bodies);
        }
        for key in keys {
            show(world, bodies, key);
        }
    });
}

/// What systems wrote in a body's data.
fn take_written(world: &mut World, bodies: &mut WaterBodies, key: u64) {
    let Some(standing) = bodies.by.get(&key) else {
        return;
    };
    let (entity, was) = (standing.entity, standing.data);
    let (Some(now), Some(origin)) = (
        world.get::<WaterBodyData>(entity).copied(),
        origin_of(world, entity),
    ) else {
        return;
    };
    if now == was {
        return;
    }
    let finite = |v: f32, or: f32| if v.is_finite() { v } else { or };
    if now.color != was.color || now.clarity != was.clarity {
        let color = [0, 1, 2].map(|c| finite(now.color[c], was.color[c]));
        let clarity = finite(now.clarity, was.clarity).max(0.02);
        if let Some(water) = world.get_mut::<WaterBodyComponent>(entity) {
            water.body.set_look(color, clarity);
        }
        if let Some(standing) = bodies.by.get_mut(&key) {
            (standing.data.color, standing.data.clarity) = (color, clarity);
        }
    }
    if slopes(world, entity) {
        return;
    }
    let rate = finite(now.rate, was.rate).max(0.0);
    if now.level != was.level && now.level.is_finite() {
        send(world, bodies, key, now.level - origin.y, 0.0);
        settle(world, bodies, key);
        send(world, bodies, key, now.level - origin.y, rate);
    }
    if (now.target != was.target || (now.rate != was.rate && now.level == was.level))
        && now.target.is_finite()
    {
        send(world, bodies, key, now.target - origin.y, rate);
    }
}

/// Surveys the ground again under water it changed for. Whether it did.
fn follow_ground(world: &mut World, bodies: &mut WaterBodies, key: u64) -> bool {
    let Some(poured) = bodies.by.get_mut(&key).and_then(|s| s.poured.as_mut()) else {
        return false;
    };
    poured.wait = poured.wait.saturating_sub(1);
    if !poured.stale || poured.wait > 0 {
        return false;
    }
    poured.stale = false;
    poured.wait = (poured.pool.corners() / SURVEY_RATE) as u32;
    let terrain = poured.terrain;
    // Water of other bodies, which what it runs into rises from.
    let others: Vec<Pool> = bodies
        .by
        .iter()
        .filter(|(other, _)| **other != key)
        .filter_map(|(_, s)| s.poured.as_ref())
        .filter(|p| p.terrain == terrain)
        .map(|p| p.pool.clone())
        .collect();
    let parted = on_land(world, bodies, key, |poured, land| {
        poured
            .pool
            .reground(land, |at| {
                let levels = others.iter().filter_map(|other| other.level_at(at));
                levels.reduce(f32::max)
            })
            .parted
    })
    .unwrap_or_default();
    if parted.is_empty() {
        return true;
    }
    let Some(like) = bodies
        .by
        .get(&key)
        .and_then(|s| world.get::<WaterBodyComponent>(s.entity))
        .map(|water| water.body.clone())
    else {
        return true;
    };
    for pool in parted {
        let like = WaterBody {
            inflows: Vec::new(),
            ..like.clone()
        };
        pour(world, bodies, terrain, pool, like);
    }
    true
}

/// Moves one body on. Whether the ground its surface covers changed.
fn step(world: &mut World, bodies: &mut WaterBodies, key: u64, dt: f32) -> bool {
    let Some(standing) = bodies.by.get_mut(&key) else {
        return false;
    };
    let entity = standing.entity;
    let (mut reached, arrived) = match &mut standing.poured {
        Some(poured) => {
            let moving = poured.pool.moving();
            let joined = moving && poured.pool.advance(dt);
            let arrived = !poured.pool.moving();
            (joined || (moving && arrived), arrived)
        }
        None => {
            let (wanted, by) = (standing.wanted, standing.rate * dt);
            let Some(level) = world
                .get::<WaterBodyComponent>(entity)
                .map(|water| water.body.level)
            else {
                return false;
            };
            if level != wanted {
                let next = match standing.rate > 0.0 {
                    true => level + (wanted - level).clamp(-by, by),
                    false => wanted,
                };
                if let Some(water) = world.get_mut::<WaterBodyComponent>(entity) {
                    water.body.level = next;
                }
                if next == wanted {
                    mark_all(bodies);
                }
            }
            (false, level == wanted)
        }
    };
    let gone = bodies.by.get(&key).is_some_and(|s| s.removing && arrived);
    if gone && let Some(standing) = bodies.by.remove(&key) {
        clear_sheets(world, &standing);
        world.despawn(entity);
        mark_all(bodies);
        reached = false;
    }
    reached
}

/// Despawns poured bodies another has covered whole, which takes in what pours into them. Of two
/// at one level the older stays.
fn take_in(world: &mut World, bodies: &mut WaterBodies) {
    let mut born: Vec<(u64, u64)> = bodies
        .by
        .iter()
        .filter_map(|(key, s)| Some((s.poured.as_ref()?.born, *key)))
        .collect();
    born.sort_unstable_by(|a, b| b.cmp(a));
    let keys: Vec<u64> = born.into_iter().map(|(_, key)| key).collect();
    for under in &keys {
        let over = {
            let pool = |key: &u64| {
                let poured = bodies.by.get(key)?.poured.as_ref()?;
                Some((poured.terrain, &poured.pool))
            };
            let Some((terrain, below)) = pool(under) else {
                continue;
            };
            keys.iter().find(|key| {
                *key != under
                    && pool(key).is_some_and(|(on, above)| on == terrain && above.covers(below))
            })
        };
        let Some(over) = over.and_then(|key| bodies.by.get(key)).map(|s| s.entity) else {
            continue;
        };
        let Some(standing) = bodies.by.remove(under) else {
            continue;
        };
        clear_sheets(world, &standing);
        let (Some(from), Some(to)) = (origin_of(world, standing.entity), origin_of(world, over))
        else {
            continue;
        };
        let inflows = world
            .get::<WaterBodyComponent>(standing.entity)
            .map(|water| water.body.inflows.clone())
            .unwrap_or_default();
        if let Some(water) = world.get_mut::<WaterBodyComponent>(over) {
            for mut inflow in inflows {
                if water.body.inflows.len() < MAX_INFLOWS {
                    inflow.point = (Vec3::from(inflow.point) + from - to).to_array();
                    water.body.inflows.push(inflow);
                }
            }
        }
        world.despawn(standing.entity);
    }
}

/// A body's look and inflows, `by` from the space they are saved in.
fn save_look(body: &WaterBody, by: Vec3) -> WaterLookDesc {
    WaterLookDesc {
        absorption: body.absorption,
        scattering: body.scattering,
        inflows: (body.inflows.iter())
            .map(|i| {
                let point = (Vec3::from(i.point) + by).to_array();
                (point, i.direction, i.speed, i.width)
            })
            .collect(),
    }
}

fn load_look(body: &mut WaterBody, saved: &WaterLookDesc, by: Vec3) {
    body.absorption = saved.absorption;
    body.scattering = saved.scattering;
    body.inflows = (saved.inflows.iter())
        .take(MAX_INFLOWS)
        .map(|&(point, direction, speed, width)| Inflow {
            point: (Vec3::from(point) - by).to_array(),
            direction,
            speed,
            width,
        })
        .collect();
}

/// What a save keeps of the water the scene placed (ADR 0162). `id` names its entity.
pub fn save_placed_water(
    world: &World,
    id: impl Fn(Entity) -> Option<u64>,
) -> Vec<PlacedWaterDesc> {
    let bodies = world.resource::<WaterBodies>();
    let mut all: Vec<PlacedWaterDesc> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .filter_map(|(entity, water)| {
            let water = &water.body;
            let standing = bodies.and_then(|all| all.by.get(&entity.to_bits()));
            if standing.is_some_and(|s| s.poured.is_some()) || world.has::<SheetOf>(entity) {
                return None;
            }
            Some(PlacedWaterDesc {
                water: id(entity)?,
                level: water.level,
                target: standing.map_or(water.level, |s| s.wanted),
                rate: standing.map_or(0.0, |s| s.rate),
                look: save_look(water, Vec3::ZERO),
                dry: (water.dry.as_deref()).map_or_else(Vec::new, |mask| runs_of(mask.cells())),
                removing: standing.is_some_and(|s| s.removing),
            })
        })
        .collect();
    all.sort_by_key(|water| water.water);
    all
}

/// Puts water the scene placed back as it was saved.
pub fn load_placed_water(world: &mut World, entity: Entity, saved: &PlacedWaterDesc) -> bool {
    let river = slopes(world, entity);
    let Some(water) = world.get_mut::<WaterBodyComponent>(entity) else {
        return false;
    };
    load_look(&mut water.body, &saved.look, Vec3::ZERO);
    if river {
        return true;
    }
    water.body.level = saved.level;
    let cells = (saved.dry.iter())
        .flat_map(|&(x, z, count)| (0..count.min(1 << 20) as i32).map(move |i| (x + i, z)));
    water.body.dry = (!saved.dry.is_empty()).then(|| DryMask::of_cells(cells).into());
    if saved.level != saved.target || saved.removing {
        with_bodies(world, |world, bodies| {
            if know(world, bodies, entity) {
                let key = entity.to_bits();
                send(world, bodies, key, saved.target, saved.rate);
                if let Some(standing) = bodies.by.get_mut(&key) {
                    standing.removing = saved.removing;
                }
            }
        });
    }
    true
}

/// What a save keeps of the water poured onto terrains, in the order it was (ADR 0162). `id`
/// names a terrain.
pub fn save_poured_water(
    world: &World,
    id: impl Fn(Entity) -> Option<u64>,
) -> Vec<PouredWaterDesc> {
    let Some(bodies) = world.resource::<WaterBodies>() else {
        return Vec::new();
    };
    let mut all: Vec<(u64, PouredWaterDesc)> = (bodies.by.values())
        .filter_map(|standing| {
            let poured = standing.poured.as_ref()?;
            let pool = &poured.pool;
            let water = world.get::<WaterBodyComponent>(standing.entity)?;
            let by = origin_of(world, standing.entity)? - origin_of(world, poured.terrain)?;
            // Where it was poured in may have run dry, or been built up, since.
            let wet = pool.wet().find(|(at, _)| *at == pool.source());
            let lowest = || {
                pool.wet()
                    .min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
            };
            let source = wet.or_else(lowest).map_or(pool.source(), |(at, _)| at);
            Some((
                poured.born,
                PouredWaterDesc {
                    terrain: id(poured.terrain)?,
                    source,
                    level: pool.level(),
                    target: pool.goal(),
                    rate: pool.rate(),
                    look: save_look(&water.body, by),
                    removing: standing.removing,
                },
            ))
        })
        .collect();
    all.sort_by_key(|(born, _)| *born);
    all.into_iter().map(|(_, water)| water).collect()
}

/// Pours saved water onto `terrain` again, at the level it had, and sends it on its way.
pub fn load_poured_water(
    world: &mut World,
    terrain: Entity,
    saved: &PouredWaterDesc,
) -> Option<Entity> {
    with_bodies(world, |world, bodies| {
        let origin = origin_of(world, terrain)?;
        let seas = seas(world, bodies, origin);
        let stream = world.get::<TerrainStream>(terrain)?;
        let mut land = TerrainLand::new(stream, &seas);
        // At once to the level it had; one that had only begun starts again.
        let pool = match Pool::new(&mut land, saved.source, saved.level, 0.0) {
            Some(mut pool) => {
                pool.advance(0.0);
                pool.set_level(&mut land, saved.target, saved.rate);
                pool
            }
            None => Pool::new(&mut land, saved.source, saved.target, saved.rate)?,
        };
        let entity = pour(world, bodies, terrain, pool, still_water())?;
        let by = origin_of(world, entity)? - origin;
        if let Some(water) = world.get_mut::<WaterBodyComponent>(entity) {
            load_look(&mut water.body, &saved.look, by);
        }
        let key = entity.to_bits();
        if let Some(standing) = bodies.by.get_mut(&key) {
            standing.removing = saved.removing;
        }
        show(world, bodies, key);
        Some(entity)
    })
}

/// Despawns poured water, whose terrains are going, and forgets the rest.
pub fn clear_poured_water(world: &mut World) {
    let Some(bodies) = world.remove_resource::<WaterBodies>() else {
        return;
    };
    for standing in bodies.by.into_values() {
        if standing.poured.is_some() {
            clear_sheets(world, &standing);
            world.despawn(standing.entity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::Transform;
    use ackee_terrain::edit::TerrainEdits;
    use ackee_terrain::{
        StreamingRequest, StreamingSettings, TerrainLayer, TerrainManifest, TerrainStreamer,
    };

    const DT: f32 = 1.0 / 60.0;

    fn at(x: f32, y: f32, z: f32) -> AckeeVec3 {
        AckeeVec3 { x, y, z }
    }

    /// A 2 × 2 terrain 1024 m across, flat at a world height of 30 m, its entity at 10.
    struct Game {
        world: World,
        host: crate::ScriptHost,
        terrain: Entity,
    }

    impl Game {
        fn new() -> Self {
            let manifest = TerrainManifest::new((2, 2), vec![TerrainLayer::new("grass")]);
            let terrain = Terrain {
                asset: "/nowhere/test.terrain.ron".into(),
                world_size: 1024.0,
                height_scale: 100.0,
                layer: "terrain".into(),
                friction: 0.8,
                layer_friction: Vec::new(),
                load_radius: 2000.0,
                tile_budget: 16,
            };
            let mut stream = TerrainStreamer::new(
                &terrain.asset,
                manifest.clone(),
                terrain.layout(&manifest),
                StreamingSettings::default(),
            );
            for (x, z) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                stream.set_tile_override(x, z, Arc::new(TileData::flat(13107)));
            }
            stream.update(&[StreamingRequest {
                position: Vec3::ZERO,
                reach: 2000.0,
                required: 2000.0,
            }]);
            let mut world = World::new();
            let terrain = world.spawn_bundle((
                Transform::from_translation(Vec3::new(0.0, 10.0, 0.0)),
                terrain,
                TerrainStream(stream),
            ));
            Self {
                world,
                host: crate::ScriptHost::new(),
                terrain,
            }
        }

        fn call<T>(&mut self, with: impl FnOnce(&mut HostState, &mut World) -> T) -> T {
            let mut state = HostState::new(&self.host);
            with(&mut state, &mut self.world)
        }

        /// Levels a strip at a world height and tells the water, as the frame's end does.
        fn level(&mut self, path: &[AckeeVec3], width: f32) {
            let changed = self.call(|state, world| {
                crate::api_terraform::terrain_flatten_path(state, world, path, width, 4.0, 0)
            });
            assert!(changed);
            let edits = self.world.resource_mut::<TerrainEdits>().unwrap().take();
            let here: Vec<_> = edits.iter().map(|&(_, tile, rect)| (tile, rect)).collect();
            water_ground_changed(&mut self.world, self.terrain, &here);
        }

        fn run(&mut self, seconds: f32) {
            for _ in 0..(seconds / DT).round() as u32 {
                update_water_bodies(&mut self.world, DT);
            }
        }

        fn fill(&mut self, x: f32, z: f32, level: f32, rate: f32) -> AckeeEntity {
            self.call(|state, world| water_fill(state, world, at(x, 0.0, z), level, rate))
        }

        fn level_of(&mut self, body: AckeeEntity) -> Option<f32> {
            self.world
                .get::<WaterBodyData>(from_abi_entity(body))
                .map(|data| data.level)
        }

        fn over(&mut self, x: f32, z: f32) -> Option<Entity> {
            body_at(&self.world, x, z)
        }

        fn place(&mut self, body: WaterBody, y: f32) -> AckeeEntity {
            let entity = self.world.spawn_bundle((
                Transform::from_translation(Vec3::new(0.0, y, 0.0)),
                WaterBodyComponent {
                    asset: "x.water.ron".into(),
                    body,
                },
            ));
            to_abi_entity(entity)
        }
    }

    #[test]
    fn dug_ground_fills_at_the_rate_asked_and_stops_at_the_level() {
        let mut game = Game::new();
        assert_eq!(game.fill(100.0, 100.0, 25.0, 1.0), AckeeEntity::default());
        game.level(&[at(100.0, 20.0, 100.0)], 40.0);
        let body = game.fill(100.0, 100.0, 25.0, 1.0);
        assert_ne!(body, AckeeEntity::default());
        game.run(2.0);
        let partway = game.level_of(body).unwrap();
        assert!((partway - 22.0).abs() < 0.1, "{partway}");
        game.run(4.0);
        assert!((game.level_of(body).unwrap() - 25.0).abs() < 1e-3);
        let entity = from_abi_entity(body);
        let data = *game.world.get::<WaterBodyData>(entity).unwrap();
        // A disc 40 m across and half the way up its 4 m of slope.
        assert!((1200.0..1700.0).contains(&data.area), "{data:?}");
        assert_eq!(game.over(100.0, 100.0), Some(entity));
        assert_eq!(game.over(160.0, 100.0), None);
    }

    #[test]
    fn water_there_at_once_has_its_area_at_once() {
        let mut game = Game::new();
        game.level(&[at(100.0, 20.0, 100.0)], 40.0);
        let body = game.fill(100.0, 100.0, 25.0, 0.0);
        let data = game.world.get::<WaterBodyData>(from_abi_entity(body));
        assert!(data.is_some_and(|d| d.area > 1000.0), "{data:?}");
    }

    #[test]
    fn water_runs_into_a_trench_dug_beside_it_and_a_dam_parts_it() {
        let mut game = Game::new();
        game.level(&[at(100.0, 20.0, 100.0)], 40.0);
        let body = game.fill(100.0, 100.0, 25.0, 0.0);
        game.level(&[at(100.0, 20.0, 100.0), at(200.0, 20.0, 100.0)], 16.0);
        game.run(8.0);
        assert_eq!(game.over(195.0, 100.0), Some(from_abi_entity(body)));
        game.level(&[at(150.0, 30.0, 70.0), at(150.0, 30.0, 130.0)], 10.0);
        game.run(0.5);
        let far = game.over(195.0, 100.0).expect("water on the far side");
        assert_ne!(far, from_abi_entity(body));
        assert!(game.call(|state, world| water_set_level(
            state,
            world,
            to_abi_entity(far),
            22.0,
            0.0
        )));
        assert!((game.level_of(body).unwrap() - 25.0).abs() < 1e-3);
        assert!((game.level_of(to_abi_entity(far)).unwrap() - 22.0).abs() < 1e-3);
        // The dam gone, they are one again.
        game.level(&[at(140.0, 20.0, 100.0), at(160.0, 20.0, 100.0)], 16.0);
        game.run(8.0);
        assert_eq!(game.over(195.0, 100.0), game.over(100.0, 100.0));
        assert_eq!(
            game.world.query_ref::<(Entity, &WaterBodyData)>().count(),
            1
        );
    }

    #[test]
    fn a_scenes_lake_rises_and_drains_and_a_river_does_not() {
        let mut game = Game::new();
        let lake = WaterBody::parse(
            "(shape: Lake(shore: [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0)]), level: 2.0)",
        )
        .unwrap();
        let river = WaterBody::parse(
            "(shape: River(points: [(0.0, 2.0, 0.0), (20.0, 1.0, 0.0)], width: 4.0))",
        )
        .unwrap();
        let (lake, river) = (game.place(lake, 30.0), game.place(river, 30.0));
        assert!(game.call(|state, world| water_set_level(state, world, lake, 35.0, 2.0)));
        game.run(1.0);
        assert!((game.level_of(lake).unwrap() - 34.0).abs() < 0.05);
        game.run(1.0);
        assert!((game.level_of(lake).unwrap() - 35.0).abs() < 1e-3);
        assert!(!game.call(|state, world| water_set_level(state, world, river, 35.0, 2.0)));
        // Drained, and gone.
        assert!(game.call(|state, world| water_remove(state, world, lake, 10.0)));
        game.run(3.0);
        assert!(!game.world.is_alive(from_abi_entity(lake)));
        assert!(game.world.is_alive(from_abi_entity(river)));
    }

    #[test]
    fn what_a_system_writes_moves_and_colours_the_water() {
        let mut game = Game::new();
        game.level(&[at(0.0, 20.0, 0.0)], 40.0);
        let body = from_abi_entity(game.fill(0.0, 0.0, 22.0, 0.0));
        game.run(0.1);
        let data = game.world.get_mut::<WaterBodyData>(body).unwrap();
        (data.target, data.rate, data.color, data.clarity) = (26.0, 2.0, [0.5, 0.3, 0.1], 1.5);
        game.run(3.0);
        let data = *game.world.get::<WaterBodyData>(body).unwrap();
        assert!((data.level - 26.0).abs() < 1e-3, "{data:?}");
        assert_eq!((data.color, data.clarity), ([0.5, 0.3, 0.1], 1.5));
        let (color, clarity) = game
            .world
            .get::<WaterBodyComponent>(body)
            .unwrap()
            .body
            .look();
        assert!((color[0] - 0.5).abs() < 0.02 && (clarity - 1.5).abs() < 0.02);
    }

    #[test]
    fn the_sea_stays_out_of_ground_it_is_kept_off_until_it_is_let_back() {
        let mut game = Game::new();
        let sea = game.place(WaterBody::parse("(shape: Ocean)").unwrap(), 25.0);
        // Ground below the sea is under it, so there is nothing to pour into.
        game.level(&[at(0.0, 20.0, 0.0)], 40.0);
        assert_eq!(game.over(0.0, 0.0), Some(from_abi_entity(sea)));
        assert_eq!(game.fill(0.0, 0.0, 24.0, 0.0), AckeeEntity::default());
        let strip = [at(0.0, 0.0, 0.0)];
        let keep = |game: &mut Game, on: bool| {
            game.call(|state, world| water_keep_out(state, world, &strip, 60.0, on))
        };
        assert!(keep(&mut game, true) && !keep(&mut game, true));
        assert_eq!(game.over(0.0, 0.0), None);
        assert_eq!(game.over(80.0, 0.0), Some(from_abi_entity(sea)));
        let dock = game.fill(0.0, 0.0, 24.0, 0.0);
        assert_eq!(game.over(0.0, 0.0), Some(from_abi_entity(dock)));
        assert!(game.call(|state, world| water_remove(state, world, dock, 0.0)));
        assert_eq!(game.over(0.0, 0.0), None);
        assert!(keep(&mut game, false));
        assert_eq!(game.over(0.0, 0.0), Some(from_abi_entity(sea)));
    }
}
