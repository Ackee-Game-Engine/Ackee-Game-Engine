//! Vehicles with `dynamics` in the engine (ABI 1.66, ADR 0167): what their wheels are over, and the
//! rules their step is made of.
//!
//! Before each step of the physics [`begin`] hands over what systems wrote, looks up the ground and
//! the weather under every wheel and switches the three parts of the solving off. The rules
//! `vehicle.input`, `vehicle.solve` and `vehicle.wear` each switch theirs on again, so one that a
//! game has switched off or put a system of its own in the place of leaves its part undone.

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_physics::{Physics, SurfaceMaterial, Vehicle, VehicleParts, WheelOver};
use ackee_scene::hierarchy::world_transform;
use ackee_terrain::{TerrainQuery, TerrainStream};

/// What each painted layer of a terrain is like to drive on; a dry road for none.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainSurfaces(pub Vec<Option<SurfaceMaterial>>);

impl Component for TerrainSurfaces {}

/// Before the rules of a vehicle's step.
pub(crate) fn begin(world: &mut World) {
    ackee_script_host::take_vehicle_data(world);
    ackee_script_host::take_vehicle_setup(world);
    if let Some(physics) = world.resource_mut::<Physics>() {
        physics.set_vehicle_parts(VehicleParts {
            input: false,
            solve: false,
            wear: false,
        });
    }
    let over = ground(world);
    for (entity, over, air) in over {
        if let Some(vehicle) = world.get_mut::<Vehicle>(entity) {
            (vehicle.over, vehicle.air) = (over, air);
        }
    }
}

/// One of the rules: does its part this step.
pub(crate) fn switch_on(world: &mut World, part: impl FnOnce(&mut VehicleParts)) {
    if let Some(physics) = world.resource_mut::<Physics>() {
        let mut parts = physics.vehicle_parts();
        part(&mut parts);
        physics.set_vehicle_parts(parts);
    }
}

/// What the terrain is made of under each wheel, how wet it is there and how warm the air.
fn ground(world: &World) -> Vec<(Entity, Vec<WheelOver>, f32)> {
    let driven =
        || (world.query_ref::<(Entity, &Vehicle)>()).filter(|(_, v)| v.desc.dynamics.is_some());
    if driven().next().is_none() {
        return Vec::new();
    }
    let air =
        (world.resource::<crate::weather::Weather>()).map_or(20.0, |weather| weather.temperature());
    let grid = world.resource::<crate::surface::SurfaceGrid>();
    let mut terrains: Vec<(
        Entity,
        Vec3,
        TerrainQuery<'_, _>,
        &[Option<SurfaceMaterial>],
    )> = (world.query_ref::<(Entity, &TerrainStream, &TerrainSurfaces)>())
        .filter_map(|(entity, stream, surfaces)| {
            let at = world_transform(world, entity)?.translation;
            let query = TerrainQuery::new(*stream.0.layout(), &stream.0);
            Some((entity, at, query, &surfaces.0[..]))
        })
        .collect();
    terrains.sort_unstable_by_key(|(entity, ..)| entity.to_bits());
    driven()
        .filter_map(|(entity, vehicle)| {
            let at = world_transform(world, entity)?;
            let over = (vehicle.desc.wheels.iter())
                .map(|wheel| {
                    let p = at.translation + at.rotation * Vec3::from_array(wheel.position);
                    let terrain = terrains.iter().find_map(|(_, origin, query, surfaces)| {
                        let (x, z) = ackee_terrain::local_xz(p.x, p.z, *origin);
                        *surfaces.get(query.layer_at(x as f32, z as f32)?)?
                    });
                    WheelOver {
                        terrain,
                        wetness: grid.map_or(0.0, |g| g.wetness_at(p.x, p.z).clamp(0.0, 1.0)),
                    }
                })
                .collect();
            Some((entity, over, air))
        })
        .collect()
}
