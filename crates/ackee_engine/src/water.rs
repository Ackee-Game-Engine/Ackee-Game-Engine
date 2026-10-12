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
use ackee_physics::{Floating, Physics, Swimmer};
use ackee_scene::hierarchy::world_transform;
use ackee_scene::water::{BuoyancyDesc, SwimmerDesc, WaterBodyDesc};
use ackee_water::{Buoyancy, WaterBody, WaterField};

/// A body of water placed at its entity.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterBodyComponent {
    /// The `*.water.ron`, relative to the asset root.
    pub asset: String,
    pub body: WaterBody,
}

impl Component for WaterBodyComponent {}

/// The field last handed to the physics, to tell when it changed.
#[derive(Debug, Clone, Default)]
struct WaterFieldBuilt(Arc<WaterField>);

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
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.set_water(field);
    }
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
