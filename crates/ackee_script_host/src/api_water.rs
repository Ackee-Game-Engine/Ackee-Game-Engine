//! ABI 1.35 engine functions (Phase 52): the water's surface, depth and flow over a point,
//! a floating body's settings, and whether an entity is in the water. All of it reads the
//! physics' water, on the simulation's clock.

use crate::api::HostState;
use ackee_abi_core::OptOut;
use ackee_ecs::World;

use ackee_physics::{Floating, Physics};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::{AckeeEntity, AckeeVec3};

use crate::api_gameplay::abi_vec3;
use crate::from_abi_entity;

fn query(world: &World, x: f32, z: f32) -> Option<ackee_physics::WaterQuery> {
    if !x.is_finite() || !z.is_finite() {
        return None;
    }
    world.resource::<Physics>()?.water_query(x, z)
}

pub(crate) fn water_height_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    out: OptOut<'_, f32>,
) -> bool {
    let Some(water) = query(world, x, z) else {
        return false;
    };
    out.set(water.height);
    true
}

pub(crate) fn water_depth_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    out: OptOut<'_, f32>,
) -> bool {
    let Some(water) = query(world, x, z) else {
        return false;
    };
    out.set(water.depth);
    true
}

pub(crate) fn water_flow_at(
    _: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    out: OptOut<'_, AckeeVec3>,
) -> bool {
    let Some(water) = query(world, x, z) else {
        return false;
    };
    out.set(abi_vec3(water.flow));
    true
}

pub(crate) fn buoyancy_set(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    density: f32,
    linear_drag: f32,
    angular_drag: f32,
) -> bool {
    if ![density, linear_drag, angular_drag]
        .iter()
        .all(|v| v.is_finite())
    {
        return false;
    }
    let Some(floating) = world.get_mut::<Floating>(from_abi_entity(entity)) else {
        return false;
    };
    floating.buoyancy.density = density.max(0.0);
    floating.buoyancy.linear_drag = linear_drag.max(0.0);
    floating.buoyancy.angular_drag = angular_drag.max(0.0);
    true
}

pub(crate) fn in_water(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> bool {
    let entity = from_abi_entity(entity);
    let origin = world_transform(world, entity).map(|t| t.translation);
    world
        .resource::<Physics>()
        .is_some_and(|physics| physics.in_water(entity, origin))
}
