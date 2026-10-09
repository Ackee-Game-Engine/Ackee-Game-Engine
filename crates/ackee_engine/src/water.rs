//! Water in a game (Phase 52): water bodies placed by scenes, what floats on them and who
//! swims in them, and what gameplay asks of them.
//!
//! An entity with a `water_body` section gets a [`WaterBodyComponent`] holding its
//! `*.water.ron`. Before each physics step the bodies, where their entities stand, are handed
//! to the physics as one [`WaterField`] (only when they changed), which floats `buoyancy`
//! bodies and lets `swimmer` characters swim, on the simulation's clock. Gameplay's queries
//! read the same field at the same time, so every machine sees the same water.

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

/// Every placed water body, in a stable order.
pub fn field(world: &World) -> WaterField {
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
        field.add(origin, body);
    }
    field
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

/// What gameplay is told about the water over a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterQuery {
    /// The surface height, waves included.
    pub height: f32,
    /// How deep the water is there: the surface above the ground (or the body's bed where no
    /// ground is found within a kilometre).
    pub depth: f32,
    /// The water's velocity at the surface.
    pub flow: Vec3,
}

/// The water over a world point now, as the physics has it.
pub fn water_at(world: &World, x: f32, z: f32) -> Option<WaterQuery> {
    let physics = world.resource::<Physics>()?;
    let point = physics.water().at(x, z, physics.water_time())?;
    let below = physics
        .raycast(Vec3::new(x, point.height, z), Vec3::NEG_Y, 1000.0, None)
        .map(|hit| hit.distance);
    let body = &physics.water().bodies[point.body];
    let depth = below.unwrap_or(body.body.depth);
    Some(WaterQuery {
        height: point.height,
        depth,
        flow: point.velocity,
    })
}

/// Whether an entity is in the water: a swimmer swimming, a floating body touching it, or any
/// other entity with its origin under the surface.
pub fn in_water(world: &World, entity: Entity) -> bool {
    let Some(physics) = world.resource::<Physics>() else {
        return false;
    };
    if physics.is_swimming(entity) {
        return true;
    }
    if let Some(submerged) = physics.submerged(entity) {
        return submerged > 0.0;
    }
    let Some(at) = world_transform(world, entity).map(|t| t.translation) else {
        return false;
    };
    physics
        .water()
        .at(at.x, at.z, physics.water_time())
        .is_some_and(|w| w.height > at.y)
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

/// Moves every water surface's waves to the physics' water clock, so what is drawn is what
/// floats. A system, after the physics.
pub fn update_surfaces(world: &mut World) {
    attach_surfaces(world);
    let time = world.resource::<Physics>().map_or(0.0, Physics::water_time);
    let entities: Vec<Entity> = world
        .query_ref::<(Entity, &ackee_render::water::WaterSurface)>()
        .map(|(e, _)| e)
        .collect();
    for entity in entities {
        if let Some(surface) = world.get_mut::<ackee_render::water::WaterSurface>(entity) {
            surface.time = time;
        }
    }
}
