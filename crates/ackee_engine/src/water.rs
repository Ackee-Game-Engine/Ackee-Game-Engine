//! Water in a game (Phase 52): water bodies placed by scenes, what floats on them and who
//! swims in them, and what gameplay asks of them.
//!
//! An entity with a `water_body` section gets a [`WaterBodyComponent`] holding its
//! `*.water.ron`. Before each physics step the bodies, where their entities stand, are handed
//! to the physics as one [`WaterField`] (only when they changed), which floats `buoyancy`
//! bodies and lets `swimmer` characters swim, on the simulation's clock. Gameplay's queries
//! read the same field at the same time, so every machine sees the same water. Waves that
//! follow the weather swell and calm with its wind, in the physics and on screen alike.

use std::path::Path;
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
pub use ackee_physics::WaterBodyComponent;
use ackee_physics::{Floating, Physics, Swimmer};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::water::{BuoyancyDesc, SwimmerDesc, WaterBodyDesc};
use ackee_water::{Buoyancy, WaterBody, WaterField};

/// The field last handed to the physics, to tell when it changed.
#[derive(Debug, Clone, Default)]
struct WaterFieldBuilt(Arc<WaterField>);

/// The bodies of the field the physics has, by index in it (a hollow still filling as the body
/// it is part of).
#[derive(Debug, Clone, Default)]
struct WaterFieldBodies(Vec<Entity>);

/// What an entity with a collider wears while it is in water: the query term `"InWater"`
/// (ABI 1.61, `AckeeInWaterData`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InWater {
    pub body: ackee_script_api::AckeeEntity,
    /// Metres from the surface down to the lowest of its collider.
    pub depth: f32,
    /// How much of its collider's height is under, 0 to 1.
    pub submerged: f32,
}

impl Component for InWater {}

const _: () = {
    assert!(size_of::<InWater>() == size_of::<ackee_script_api::AckeeInWaterData>());
    assert!(
        std::mem::offset_of!(InWater, submerged)
            == std::mem::offset_of!(ackee_script_api::AckeeInWaterData, submerged)
    );
};

pub const WATER_ENTER: &str = "water.Enter";
pub const WATER_EXIT: &str = "water.Exit";

/// How deep a collider must be before it is in the water, and how far clear before it is out:
/// a body bobbing at the surface neither enters nor leaves with every wave.
const ENTERS_AT: f32 = 0.02;
const LEAVES_AT: f32 = -0.05;
/// What does not move is looked at once in this many ticks.
const STILL_EVERY: u64 = 16;

/// Reads a `water_body` section's file.
pub fn load_body(asset_root: &Path, desc: &WaterBodyDesc) -> Result<WaterBodyComponent, String> {
    let path = asset_root.join(&desc.asset);
    let text = ackee_vfs::read_to_string(&path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let body = WaterBody::parse(&text).map_err(|e| format!("`{}`: {e}", desc.asset))?;
    Ok(WaterBodyComponent {
        asset: desc.asset.clone(),
        body,
    })
}

/// A body's buoyancy from its `buoyancy` section and its collider's box (its half extents):
/// pontoons at the four corners of its middle, the box's volume displaced.
pub fn floating(desc: &BuoyancyDesc, half: Vec3) -> Floating {
    Floating {
        buoyancy: Buoyancy {
            pontoons: Buoyancy::box_pontoons(half),
            volume: 8.0 * half.x * half.y * half.z,
            height: 2.0 * half.y,
            density: desc.density,
            linear_drag: desc.linear_drag,
            angular_drag: desc.angular_drag,
        },
    }
}

/// A character's swimming.
pub fn swimmer(desc: &SwimmerDesc) -> Swimmer {
    Swimmer(*desc)
}

/// The weather's steady wind as the water feels it, to a tenth of a metre a second, so a
/// wind in transition rebuilds the waves every so often rather than every tick. `None`
/// without weather. The gust is left out: a sea answers the wind over minutes, not a puff.
pub fn weather_wind(world: &World) -> Option<f32> {
    let weather = world.resource::<crate::weather::Weather>()?;
    Some((weather.wind_speed() * 10.0).round() / 10.0)
}

/// Every placed water body, in a stable order.
pub fn field(world: &World) -> WaterField {
    let wind = weather_wind(world);
    let mut bodies: Vec<(u64, Vec3, WaterBody)> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .map(|(entity, water)| {
            let origin = world_transform(world, entity).map_or(Vec3::ZERO, |t| t.translation);
            (entity.to_bits(), origin, water.body.clone())
        })
        .collect();
    bodies.sort_by_key(|(bits, _, _)| *bits);
    let mut field = WaterField::default();
    for (_, origin, body) in bodies {
        field.add_in_wind(origin, body, wind);
    }
    field
}

/// Moves the water the physics was last handed with the world (a floating origin's rebase,
/// Phase 55c), so the next sync finds the bodies where it expects them and the sea goes on as
/// it was rather than starting over.
pub(crate) fn shift_built(world: &mut World, delta: Vec3) {
    if let Some(built) = world
        .resource::<WaterFieldBuilt>()
        .map(|b| b.0.shifted(delta))
    {
        world.insert_resource(WaterFieldBuilt(Arc::new(built)));
    }
}

/// Hands the physics the water bodies when they changed. A system, before the physics step.
pub fn sync_water(world: &mut World) {
    if world.resource::<Physics>().is_none() {
        return;
    }
    let field = field(world);
    let unchanged = world
        .resource::<WaterFieldBuilt>()
        .is_some_and(|built| *built.0 == field);
    if unchanged {
        return;
    }
    let field = Arc::new(field);
    world.insert_resource(WaterFieldBuilt(field.clone()));
    let mut bodies: Vec<Entity> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .map(|(entity, _)| entity)
        .collect();
    bodies.sort_by_key(|entity| entity.to_bits());
    for entity in &mut bodies {
        if let Some(sheet) = world.get::<ackee_script_host::SheetOf>(*entity) {
            *entity = sheet.0;
        }
    }
    world.insert_resource(WaterFieldBodies(bodies));
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.set_water(field);
    }
}

/// The rule `water.fill` (ABI 1.61, ADR 0161): moves every body of water on to the level it was
/// sent to and has poured water follow the ground. A system, before [`sync_water`].
pub fn fill_water(world: &mut World) {
    let dt = world
        .resource::<ackee_core::FixedTime>()
        .map_or(0.0, |time| time.step_secs());
    ackee_script_host::update_water_bodies(world, dt);
}

/// The rule `water.contact` (ABI 1.61): every entity whose collider is in water wears
/// [`InWater`], and hears `water.Enter` and `water.Exit`. A system, after the physics step.
pub fn mark_in_water(world: &mut World) {
    let wet: std::collections::BTreeMap<u64, InWater> = world
        .query_ref::<(Entity, &InWater)>()
        .map(|(entity, water)| (entity.to_bits(), *water))
        .collect();
    let tick = world
        .resource::<ackee_core::FixedTime>()
        .map_or(0, |time| time.tick());
    let Some(physics) = world.resource::<Physics>() else {
        return;
    };
    let (field, time) = (physics.water_shared(), physics.water_time());
    if field.bodies.is_empty() && wet.is_empty() {
        return;
    }
    let turn = |entity: Entity| u64::from(entity.index()) % STILL_EVERY == tick % STILL_EVERY;
    let boxes = physics.collider_boxes(|entity, moves| moves || turn(entity));
    let mut now: Vec<(Entity, Option<InWater>)> = Vec::new();
    for (entity, lo, hi) in boxes {
        let was = wet.get(&entity.to_bits());
        let found = touching(world, &field, time, lo, hi, was.is_some());
        if found.is_some() || was.is_some() {
            now.push((entity, found));
        }
    }
    // One whose collider went is in nothing.
    for bits in wet.keys() {
        let entity = Entity::from_bits(*bits);
        let known = now.iter().any(|(e, _)| *e == entity);
        if !known
            && let Some(physics) = world.resource::<Physics>()
            && !physics.has_collider(entity)
        {
            now.push((entity, None));
        }
    }
    for (entity, found) in now {
        let was = wet.get(&entity.to_bits()).copied();
        if was.is_some_and(|was| found.is_none_or(|now| now.body != was.body)) {
            send_contact(world, entity, WATER_EXIT, was);
        }
        match (was, found) {
            (_, None) => {
                world.remove::<InWater>(entity);
            }
            (Some(was), Some(now)) if was.body == now.body => {
                let same = (was.depth - now.depth).abs() < 0.005
                    && (was.submerged - now.submerged).abs() < 0.005;
                if !same && let Some(slot) = world.get_mut::<InWater>(entity) {
                    *slot = now;
                }
            }
            (_, Some(now)) => {
                let _ = world.insert(entity, now);
                send_contact(world, entity, WATER_ENTER, found);
            }
        }
    }
}

fn send_contact(world: &mut World, entity: Entity, name: &str, water: Option<InWater>) {
    let Some(water) = water.filter(|_| world.is_alive(entity)) else {
        return;
    };
    let mut data = [0; 8];
    data[..4].copy_from_slice(&water.body.index.to_ne_bytes());
    data[4..].copy_from_slice(&water.body.generation.to_ne_bytes());
    world.send_event(Some(entity), name, &data);
}

/// The water a collider's box is in: looked for over its middle and its corners.
fn touching(
    world: &World,
    field: &WaterField,
    time: f64,
    lo: Vec3,
    hi: Vec3,
    was: bool,
) -> Option<InWater> {
    let middle = (lo + hi) * 0.5;
    let over = [
        (middle.x, middle.z),
        (lo.x, lo.z),
        (hi.x, lo.z),
        (lo.x, hi.z),
        (hi.x, hi.z),
    ];
    let deep = match was {
        true => LEAVES_AT,
        false => ENTERS_AT,
    };
    let (point, x, z) = over
        .iter()
        .filter_map(|&(x, z)| Some((field.at(x, z, time)?, x, z)))
        .filter(|(point, ..)| point.height - lo.y > deep)
        .reduce(|best, next| match next.0.height > best.0.height {
            true => next,
            false => best,
        })?;
    // In a tunnel under the bed, it is dry.
    if ackee_script_host::terrain_sample(world, x, z).is_some_and(|ground| hi.y < ground.height) {
        return None;
    }
    let body = world
        .resource::<WaterFieldBodies>()
        .and_then(|bodies| bodies.0.get(point.body).copied())?;
    let depth = (point.height - lo.y).max(0.0);
    Some(InWater {
        body: ackee_script_api::AckeeEntity {
            index: body.index(),
            generation: body.generation(),
        },
        depth,
        submerged: (depth / (hi.y - lo.y).max(1e-3)).min(1.0),
    })
}

/// The water over a world point now, as the physics has it.
pub fn water_at(world: &World, x: f32, z: f32) -> Option<ackee_physics::WaterQuery> {
    world.resource::<Physics>()?.water_query(x, z)
}

/// Whether an entity is in the water: a swimmer swimming, a floating body touching it, or any
/// other entity with its origin under the surface.
pub fn in_water(world: &World, entity: Entity) -> bool {
    let origin = world_transform(world, entity).map(|t| t.translation);
    world
        .resource::<Physics>()
        .is_some_and(|physics| physics.in_water(entity, origin))
}

/// Metres from its water at which a body's ambience has faded to nothing.
pub const AMBIENCE_REACH: f32 = 60.0;

/// The water ambience beds playing, by body entity: the loop and the level it was last sent.
#[derive(Debug, Clone, Default)]
struct WaterAmbience(std::collections::BTreeMap<u64, (crate::audio::SoundHandle, f32)>);

/// How loud a body's ambience is for a listener at `listener`: the body's level, faded with
/// the distance to its nearest water.
pub fn ambience_level(placed: &ackee_water::field::PlacedBody, listener: Vec3) -> f32 {
    let (lx, lz) = (listener.x - placed.origin.x, listener.z - placed.origin.z);
    let near = placed.body.nearest_water(lx, lz);
    let level = placed.origin.y + placed.body.rest_level(near[0], near[1]);
    let d = Vec3::new(near[0] - lx, level - listener.y, near[1] - lz).length();
    let fade = (1.0 - d / AMBIENCE_REACH).clamp(0.0, 1.0);
    placed.body.ambience_level(&placed.waves) * fade * fade
}

/// Starts, fades and stops each body's ambience loop on the ambience bus as the listener
/// moves about and the waves rise and fall (Phase 52g). A system, in the fixed step after the
/// water is handed to the physics; every change goes through the request queue, so it replays.
pub fn update_water_ambience(world: &mut World) {
    use crate::audio::{AMBIENCE_FADE, AMBIENCE_START, AMBIENCE_STEP, AMBIENCE_STOP};
    let Some(listener) = world
        .resource::<ackee_audio::Audio>()
        .map(|audio| audio.listener().position)
    else {
        return;
    };
    let Some(field) = world
        .resource::<WaterFieldBuilt>()
        .map(|built| built.0.clone())
    else {
        return;
    };
    // Every body in entity order, as the field holds them, with its index there.
    let mut all: Vec<(u64, Option<String>)> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .map(|(e, w)| (e.to_bits(), w.body.ambience.clone()))
        .collect();
    all.sort_by_key(|(bits, _)| *bits);
    let keys: Vec<(u64, usize, String)> = all
        .into_iter()
        .enumerate()
        .filter_map(|(index, (bits, path))| Some((bits, index, path?)))
        .collect();
    let mut beds = world.remove_resource::<WaterAmbience>().unwrap_or_default();
    // Bodies that have gone, or lost their ambience, stop.
    let gone: Vec<u64> = beds
        .0
        .keys()
        .filter(|k| !keys.iter().any(|(key, _, _)| key == *k))
        .copied()
        .collect();
    for key in gone {
        if let Some((handle, _)) = beds.0.remove(&key) {
            crate::audio::stop(world, handle, AMBIENCE_FADE);
        }
    }
    for (key, index, path) in keys {
        let placed = field.bodies.get(index);
        let target = placed.map_or(0.0, |p| ambience_level(p, listener));
        match beds.0.get(&key).copied() {
            Some((handle, _)) if target <= AMBIENCE_STOP => {
                crate::audio::stop(world, handle, AMBIENCE_FADE);
                beds.0.remove(&key);
            }
            Some((handle, volume)) if (target - volume).abs() >= AMBIENCE_STEP => {
                crate::audio::fade_to(world, handle, target, AMBIENCE_FADE);
                beds.0.insert(key, (handle, target));
            }
            Some(_) => {}
            None if target >= AMBIENCE_START => {
                let handle =
                    crate::audio::play_loop_on(world, ackee_audio::Bus::Ambience, &path, target);
                beds.0.insert(key, (handle, target));
            }
            None => {}
        }
    }
    world.insert_resource(beds);
}

/// What water the ground at `(x, z)`, `ground` metres up, is in, for the surface state: 1 under
/// a body's rest level; on a shore above it, from 1 at the waterline to 0 as high as the waves
/// reach (half their significant height and a little), so the swash darkens the sand; 0 dry.
/// Lake and river banks count up to a few metres beyond their edge.
pub fn ground_water(field: &WaterField, x: f32, z: f32, ground: f32) -> f32 {
    let mut out = 0.0f32;
    for placed in &field.bodies {
        let (lx, lz) = (x - placed.origin.x, z - placed.origin.z);
        let reach = placed.waves.significant_height() * 0.5 + 0.2;
        let edge = placed.body.edge(lx, lz);
        let level = match edge {
            None => placed.body.level,
            Some((d, level)) if d > -3.0 => level,
            Some(_) => continue,
        };
        let above = ground - (placed.origin.y + level);
        // `WaterBody::contains`, from the edge already found rather than a second walk of it.
        let inside = edge.is_none_or(|(d, _)| d >= 0.0);
        let here = if above < 0.0 && inside {
            1.0
        } else {
            (1.0 - above.max(0.0) / reach).clamp(0.0, 0.99)
        };
        out = out.max(here);
    }
    out
}

/// How far under the surface the ground must lie to be in the `water` nav area: water shallower
/// than this is waded, and stays ground.
pub const NAV_WATER_DEPTH: f32 = 0.5;

/// The size of the boxes a body's nav area is laid in.
const NAV_CELL: f32 = 1.0;

/// The boxes that paint the scene's `water` nav area (`area`) under every body: from far below
/// its bed to [`NAV_WATER_DEPTH`] under its surface, over the ground it covers. A lake, river or
/// pool is covered in runs of cells along X, each at one level; an ocean is one box as wide as
/// any scene.
pub fn nav_volumes(world: &World, area: u8) -> Vec<ackee_nav::AreaVolume> {
    let mut out = Vec::new();
    for placed in &field(world).bodies {
        let (origin, body) = (placed.origin, &placed.body);
        let column = |x: f32, z: f32, half_x: f32, half_z: f32, level: f32| {
            let top = origin.y + level - NAV_WATER_DEPTH;
            let half_y = (body.depth + 100.0) * 0.5;
            ackee_nav::AreaVolume {
                center: Vec3::new(origin.x + x, top - half_y, origin.z + z),
                rotation: ackee_core::math::Quat::IDENTITY,
                half_extents: Vec3::new(half_x, half_y, half_z),
                area,
            }
        };
        let Some((lo, hi)) = body.bounds() else {
            out.push(column(0.0, 0.0, 100_000.0, 100_000.0, body.level));
            continue;
        };
        let columns = ((hi[0] - lo[0]) / NAV_CELL).ceil().max(1.0) as u32;
        let rows = ((hi[1] - lo[1]) / NAV_CELL).ceil().max(1.0) as u32;
        for j in 0..rows {
            let z = lo[1] + (j as f32 + 0.5) * NAV_CELL;
            // (first column, its level) of the run being laid.
            let mut run: Option<(u32, f32)> = None;
            for i in 0..=columns {
                let x = lo[0] + (i as f32 + 0.5) * NAV_CELL;
                let here = (i < columns && body.contains(x, z)).then(|| body.rest_level(x, z));
                let continues =
                    matches!((run, here), (Some((_, a)), Some(b)) if (a - b).abs() < 0.1);
                if continues {
                    continue;
                }
                if let Some((first, level)) = run.take() {
                    let width = (i - first) as f32 * NAV_CELL;
                    let x0 = lo[0] + first as f32 * NAV_CELL;
                    out.push(column(
                        x0 + width * 0.5,
                        z,
                        width * 0.5,
                        NAV_CELL * 0.5,
                        level,
                    ));
                }
                run = here.map(|level| (i, level));
            }
        }
    }
    out
}

/// Metres between a lake's, river's or pool's surface vertices.
pub const SURFACE_SPACING: f32 = 2.0;

/// Gives every water body's entity what the renderer draws of it, once.
pub fn attach_surfaces(world: &mut World) {
    let missing: Vec<(Entity, WaterBody)> = world
        .query_ref::<(Entity, &WaterBodyComponent)>()
        .filter(|(entity, _)| !world.has::<ackee_render::water::WaterSurface>(*entity))
        .map(|(entity, water)| (entity, water.body.clone()))
        .collect();
    for (entity, body) in missing {
        let _ = world.insert(
            entity,
            ackee_render::water::WaterSurface::new(body, SURFACE_SPACING),
        );
    }
}

/// Has every surface follow its body: the level it stands at, the ground it has reached, its
/// look and what pours into it.
fn refresh_surfaces(world: &mut World) {
    use ackee_render::water::WaterSurface;
    let changed: Vec<(Entity, WaterBody)> = world
        .query_ref::<(Entity, &WaterBodyComponent, &WaterSurface)>()
        .filter(|(_, water, surface)| *surface.body != water.body)
        .map(|(entity, water, _)| (entity, water.body.clone()))
        .collect();
    for (entity, body) in changed {
        if let Some(surface) = world.get_mut::<WaterSurface>(entity) {
            surface.refresh(&body);
        }
    }
    let gone: Vec<Entity> = world
        .query_ref::<(Entity, &WaterSurface)>()
        .filter(|(entity, _)| !world.has::<WaterBodyComponent>(*entity))
        .map(|(entity, _)| entity)
        .collect();
    for entity in gone {
        world.remove::<WaterSurface>(entity);
    }
}

/// Whether the listener was under water last frame, to blend the mix only on a crossing.
#[derive(Debug, Clone, Copy, Default)]
struct ListenerUnderwater(bool);

/// Seconds the `underwater` snapshot takes to blend in or out as the listener crosses the
/// surface.
pub const UNDERWATER_BLEND: f32 = 0.25;

/// Whether the listener (the active camera) is under the surface of a body.
pub fn listener_underwater(world: &World) -> bool {
    let Some(position) = world
        .resource::<ackee_audio::Audio>()
        .map(|audio| audio.listener().position)
    else {
        return false;
    };
    water_at(world, position.x, position.z).is_some_and(|at| position.y < at.height)
}

/// Blends the project's `underwater` snapshot (if it has one) in as the listener goes under
/// and out as it comes up.
fn update_underwater_audio(world: &mut World) {
    let under = listener_underwater(world);
    let was = world
        .resource::<ListenerUnderwater>()
        .is_some_and(|state| state.0);
    if under == was {
        return;
    }
    world.insert_resource(ListenerUnderwater(under));
    crate::audio::blend_snapshot(
        world,
        "underwater",
        if under { 1.0 } else { 0.0 },
        UNDERWATER_BLEND,
    );
}

/// Where each mover was at the last frame's water time, for its velocity.
#[derive(Debug, Clone, Default)]
struct MoverHistory {
    time: f64,
    positions: std::collections::BTreeMap<u64, Vec3>,
}

/// What is moving in the water this frame, for the renderer's ripples and wakes (Phase 52e):
/// every floating body touching the water and every swimmer swimming, with its velocity from
/// where it was a frame ago. Visual only.
fn update_movers(world: &mut World) {
    let Some(physics) = world.resource::<Physics>() else {
        return;
    };
    let time = physics.water_time();
    let mut found: Vec<(u64, Vec3, f32)> = Vec::new();
    for (entity, floating) in world.query_ref::<(Entity, &Floating)>() {
        if physics.submerged(entity).is_some_and(|s| s > 0.0)
            && let Some(t) = world_transform(world, entity)
        {
            let reach = floating
                .buoyancy
                .pontoons
                .iter()
                .map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt())
                .fold(0.5f32, f32::max);
            found.push((entity.to_bits(), t.translation, reach * 0.8));
        }
    }
    for (entity, _) in world.query_ref::<(Entity, &Swimmer)>() {
        if physics.is_swimming(entity)
            && let Some(t) = world_transform(world, entity)
        {
            found.push((entity.to_bits(), t.translation, 0.6));
        }
    }
    found.sort_by_key(|(bits, _, _)| *bits);
    // What pours in churns where it lands (ABI 1.61).
    let mut landings: Vec<(u64, ackee_render::water::RippleMover)> = Vec::new();
    for (entity, water) in world.query_ref::<(Entity, &WaterBodyComponent)>() {
        let (body, Some(at)) = (&water.body, world_transform(world, entity)) else {
            continue;
        };
        for inflow in &body.inflows {
            let t = inflow.fall(body.level);
            let down = (inflow.speed * inflow.direction[1]).abs() + 9.81 * t;
            // It lands now here, now there, as water does.
            let sway = ((time * 7.0).sin() * 0.3) as f32 * inflow.width;
            let [x, _, z] = inflow.at(t);
            landings.push((
                entity.to_bits(),
                ackee_render::water::RippleMover {
                    position: at.translation + Vec3::new(x + sway, body.level, z - sway),
                    velocity: Vec3::new(0.0, -down.min(8.0) * 0.5, 0.0),
                    radius: (inflow.width * 0.5).clamp(0.4, 4.0),
                },
            ));
        }
    }
    landings.sort_by_key(|(bits, _)| *bits);
    let history = world.remove_resource::<MoverHistory>().unwrap_or_default();
    let dt = (time - history.time) as f32;
    let movers = found
        .iter()
        .map(|(bits, position, radius)| {
            let velocity = match history.positions.get(bits) {
                Some(before) if dt > 1e-4 => (*position - *before) / dt,
                _ => Vec3::ZERO,
            };
            ackee_render::water::RippleMover {
                position: *position,
                velocity,
                radius: *radius,
            }
        })
        .chain(landings.into_iter().map(|(_, landing)| landing))
        .collect();
    world.insert_resource(MoverHistory {
        time,
        positions: found.iter().map(|(b, p, _)| (*b, *p)).collect(),
    });
    world.insert_resource(ackee_render::water::WaterMovers(movers));
}

/// Moves every water surface's waves to the physics' water clock, so what is drawn is what
/// floats; hands the renderer what moves in the water; and muffles the mix while the
/// listener is under. A system, after the physics.
pub fn update_surfaces(world: &mut World) {
    attach_surfaces(world);
    refresh_surfaces(world);
    update_movers(world);
    update_underwater_audio(world);
    let time = world.resource::<Physics>().map_or(0.0, Physics::water_time);
    let wind = weather_wind(world);
    let rain = world
        .resource::<crate::weather::Weather>()
        .filter(|w| w.falling_kind().wet_and_settle().0 > 0.5)
        .map_or(0.0, crate::weather::Weather::precipitation_intensity);
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &ackee_render::water::WaterSurface)>()
        .map(|(e, _)| e)
        .collect();
    for entity in entities {
        if let Some(surface) = world.get_mut::<ackee_render::water::WaterSurface>(entity) {
            surface.time = time;
            surface.rain = rain;
            if surface.body.follows_weather() && surface.wind != wind {
                surface.wind = wind;
                surface.waves = Arc::new(surface.body.wave_set_in(wind));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::Transform;

    fn lake() -> WaterBody {
        WaterBody::parse(
            "(shape: Lake(shore: [(0.0, 0.0), (20.0, 0.0), (20.0, 10.0), (0.0, 10.0)]), \
             level: 2.0, depth: 4.0, waves: Some((wind_speed: 6.0)), ambience: Some(\"lap.ogg\"))",
        )
        .unwrap()
    }

    fn world_with(body: WaterBody, at: Vec3) -> World {
        let mut world = World::new();
        let entity = world.spawn();
        let _ = world.insert(
            entity,
            Transform {
                translation: at,
                ..Default::default()
            },
        );
        let _ = world.insert(
            entity,
            WaterBodyComponent {
                asset: "lake.water.ron".into(),
                body,
            },
        );
        world
    }

    /// A crate standing in a lake hears it enter when the water reaches it and leave when it
    /// drains, once each, and wears [`InWater`] between.
    #[test]
    fn what_the_water_reaches_enters_it_and_leaves_it_as_it_drains() {
        use ackee_physics::Collider;
        let mut still = lake();
        still.waves = None;
        let mut world = world_with(still, Vec3::ZERO);
        world.insert_resource(Physics::default());
        world.insert_resource(ackee_core::FixedTime::default());
        let stands = world.spawn_bundle((
            Transform::from_translation(Vec3::new(10.0, 3.0, 5.0)),
            Collider(ackee_physics::ColliderDesc {
                shape: ackee_physics::ShapeDesc::Cuboid {
                    half_extents: [0.5; 3],
                },
                ..Default::default()
            }),
        ));
        for name in [WATER_ENTER, WATER_EXIT] {
            world.log_events(name);
        }
        let mut stand_at = |level: f32| {
            let lake = world
                .query_ref::<(Entity, &WaterBodyComponent)>()
                .map(|(entity, _)| entity)
                .next()
                .unwrap();
            world
                .get_mut::<WaterBodyComponent>(lake)
                .unwrap()
                .body
                .level = level;
            // As many ticks as what stands still may wait to be looked at.
            for _ in 0..STILL_EVERY {
                world
                    .resource_mut::<ackee_core::FixedTime>()
                    .unwrap()
                    .begin_step();
                sync_water(&mut world);
                world.resource_scope::<Physics, _>(|world, physics| physics.step_fixed(world));
                mark_in_water(&mut world);
            }
            let heard: Vec<String> = world
                .events_since(0)
                .filter_map(|event| match &event.kind {
                    ackee_ecs::EventKind::Event(name) => Some(name.clone()),
                    _ => None,
                })
                .collect();
            (world.get::<InWater>(stands).copied(), heard)
        };
        assert_eq!(stand_at(2.0), (None, Vec::new()));
        let (water, heard) = stand_at(3.0);
        let water = water.expect("in the water");
        assert!((water.depth - 0.5).abs() < 0.01 && (water.submerged - 0.5).abs() < 0.01);
        assert_eq!(heard, [WATER_ENTER]);
        assert_eq!(
            stand_at(2.0),
            (None, vec![WATER_ENTER.into(), WATER_EXIT.into()])
        );
    }

    #[test]
    fn a_lake_paints_the_water_area_under_itself_and_nowhere_else() {
        let world = world_with(lake(), Vec3::new(100.0, 10.0, 0.0));
        let volumes = nav_volumes(&world, 3);
        assert!(!volumes.is_empty());
        let painted = |p: Vec3| volumes.iter().any(|v| v.contains(p));
        // Its bed, deep under the surface, is water; wading depth and the bank are not.
        assert!(painted(Vec3::new(110.0, 9.0, 5.0)));
        assert!(!painted(Vec3::new(110.0, 11.8, 5.0)));
        assert!(!painted(Vec3::new(125.0, 9.0, 5.0)));
        assert!(!painted(Vec3::new(110.0, 9.0, 12.0)));
        assert!(volumes.iter().all(|v| v.area == 3));
    }

    #[test]
    fn the_ground_under_a_lake_is_soaked_and_its_shore_wet_by_the_swash() {
        let mut field = WaterField::default();
        field.add(Vec3::ZERO, lake());
        assert_eq!(ground_water(&field, 10.0, 5.0, 0.5), 1.0);
        let shore = ground_water(&field, 10.0, 5.0, 2.1);
        assert!(shore > 0.0 && shore < 1.0, "{shore}");
        assert_eq!(ground_water(&field, 10.0, 5.0, 5.0), 0.0);
        // Far from any water, nothing.
        assert_eq!(ground_water(&field, 60.0, 60.0, 0.0), 0.0);
    }

    /// What poured water leaves is no longer under it, so the weather dries it.
    #[test]
    fn ground_that_poured_water_left_is_out_of_it() {
        // A bed that climbs a metre for each metre along x.
        let bed = ackee_water::BedGrid {
            min: [0.0, 0.0],
            cell: 1.0,
            size: [11, 11],
            bed: (0..121).map(|i| (i % 11) as f32).collect(),
        };
        let at_level = |level: f32| {
            let mut field = WaterField::default();
            let mut body = lake();
            body.shape = ackee_water::Shape::Basin(bed.clone().into());
            (body.level, body.waves) = (level, None);
            field.add(Vec3::ZERO, body);
            ground_water(&field, 5.0, 5.0, 5.0)
        };
        assert_eq!(at_level(8.0), 1.0);
        assert_eq!(at_level(2.0), 0.0);
    }

    #[test]
    fn a_bodys_ambience_fades_with_distance_from_its_water() {
        let mut field = WaterField::default();
        field.add(Vec3::ZERO, lake());
        let placed = &field.bodies[0];
        let on = ambience_level(placed, Vec3::new(10.0, 3.0, 5.0));
        let near = ambience_level(placed, Vec3::new(30.0, 3.0, 5.0));
        let far = ambience_level(placed, Vec3::new(200.0, 3.0, 5.0));
        assert!(on > near && near > 0.0, "{on} {near}");
        assert_eq!(far, 0.0);
    }
}
