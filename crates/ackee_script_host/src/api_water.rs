//! ABI 1.35 engine functions (Phase 52): the water's surface, depth and flow over a point,
//! a floating body's settings, and whether an entity is in the water. All of it reads the
//! physics' water, on the simulation's clock.

use std::ffi::c_void;

use ackee_physics::{Floating, Physics};
use ackee_scene::hierarchy::world_transform;
use ackee_script_api::{AckeeEntity, AckeeVec3};

use crate::api::with_host;
use crate::api_gameplay::abi_vec3;
use crate::from_abi_entity;

fn query(host: *mut c_void, x: f32, z: f32) -> Option<ackee_physics::WaterQuery> {
    if !x.is_finite() || !z.is_finite() {
        return None;
    }
    with_host(host, None, |_, world| {
        world.resource::<Physics>()?.water_query(x, z)
    })
}

pub(crate) unsafe extern "C" fn water_height_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    out: *mut f32,
) -> bool {
    let Some(water) = query(host, x, z) else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable float or null.
        unsafe { out.write(water.height) };
    }
    true
}

pub(crate) unsafe extern "C" fn water_depth_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    out: *mut f32,
) -> bool {
    let Some(water) = query(host, x, z) else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: as above.
        unsafe { out.write(water.depth) };
    }
    true
}

pub(crate) unsafe extern "C" fn water_flow_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    out: *mut AckeeVec3,
) -> bool {
    let Some(water) = query(host, x, z) else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: as above.
        unsafe { out.write(abi_vec3(water.flow)) };
    }
    true
}

pub(crate) unsafe extern "C" fn buoyancy_set(
    host: *mut c_void,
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
    with_host(host, false, |_, world| {
        let Some(floating) = world.get_mut::<Floating>(from_abi_entity(entity)) else {
            return false;
        };
        floating.buoyancy.density = density.max(0.0);
        floating.buoyancy.linear_drag = linear_drag.max(0.0);
        floating.buoyancy.angular_drag = angular_drag.max(0.0);
        true
    })
}

pub(crate) unsafe extern "C" fn in_water(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_host(host, false, |_, world| {
        let entity = from_abi_entity(entity);
        let origin = world_transform(world, entity).map(|t| t.translation);
        world
            .resource::<Physics>()
            .is_some_and(|physics| physics.in_water(entity, origin))
    })
}
