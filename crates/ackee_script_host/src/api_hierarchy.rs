//! ABI 1.3: fixed-step time and the transform hierarchy.

use std::ffi::c_void;

use ackee_core::FixedTime;
use ackee_scene::Transform;
use ackee_scene::hierarchy;
use ackee_script_api::*;

use crate::api::{from_abi_transform, to_abi_transform, with_host};
use crate::{from_abi_entity, to_abi_entity};

pub(crate) unsafe extern "C" fn fixed_tick(host: *mut c_void) -> u64 {
    with_host(host, 0, |_, world| {
        world.resource::<FixedTime>().map_or(0, FixedTime::tick)
    })
}

pub(crate) unsafe extern "C" fn fixed_step_seconds(host: *mut c_void) -> f32 {
    with_host(host, 0.0, |_, world| {
        world
            .resource::<FixedTime>()
            .map_or_else(|| FixedTime::default().step_secs(), FixedTime::step_secs)
    })
}

pub(crate) unsafe extern "C" fn get_local_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeTransform,
) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        match world.get::<Transform>(from_abi_entity(entity)) {
            Some(t) => {
                // SAFETY: `out` is non-null and the module guarantees it is writable.
                unsafe { out.write(to_abi_transform(t)) };
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn set_local_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    value: *const AckeeTransform,
) -> AckeeStatus {
    if value.is_null() {
        return ACKEE_ERROR;
    }
    // SAFETY: `value` is non-null and the module guarantees it is readable.
    let value = unsafe { value.read() };
    with_host(host, ACKEE_ERROR, |_, world| {
        let entity = from_abi_entity(entity);
        let transform = from_abi_transform(&value);
        if let Some(existing) = world.get_mut::<Transform>(entity) {
            *existing = transform;
            return ACKEE_OK;
        }
        match world.insert(entity, transform) {
            Ok(()) => ACKEE_OK,
            Err(_) => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn get_parent(host: *mut c_void, entity: AckeeEntity) -> AckeeEntity {
    with_host(host, AckeeEntity::default(), |_, world| {
        hierarchy::parent(world, from_abi_entity(entity))
            .map_or_else(Default::default, to_abi_entity)
    })
}

pub(crate) unsafe extern "C" fn set_parent(
    host: *mut c_void,
    entity: AckeeEntity,
    parent: AckeeEntity,
    keep_world_transform: bool,
) -> AckeeStatus {
    with_host(host, ACKEE_ERROR, |_, world| {
        let parent = (parent.generation != 0).then(|| from_abi_entity(parent));
        match hierarchy::set_parent(world, from_abi_entity(entity), parent, keep_world_transform) {
            Ok(()) => ACKEE_OK,
            Err(error) => {
                ackee_core::log::warn!(target: "script", %error, "set_parent failed");
                ACKEE_ERROR
            }
        }
    })
}

pub(crate) unsafe extern "C" fn child_count(host: *mut c_void, entity: AckeeEntity) -> u32 {
    with_host(host, 0, |_, world| {
        u32::try_from(hierarchy::children(world, from_abi_entity(entity)).len()).unwrap_or(u32::MAX)
    })
}

pub(crate) unsafe extern "C" fn child_at(
    host: *mut c_void,
    entity: AckeeEntity,
    index: u32,
) -> AckeeEntity {
    with_host(host, AckeeEntity::default(), |_, world| {
        hierarchy::children(world, from_abi_entity(entity))
            .get(index as usize)
            .copied()
            .map_or_else(Default::default, to_abi_entity)
    })
}
