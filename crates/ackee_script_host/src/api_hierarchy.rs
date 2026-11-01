//! ABI 1.3: fixed-step time and the transform hierarchy.

use crate::api::HostState;
use ackee_abi_core::Out;
use ackee_ecs::World;

use ackee_core::FixedTime;
use ackee_scene::Transform;
use ackee_scene::hierarchy;
use ackee_script_api::*;

use crate::api::{from_abi_transform, to_abi_transform};
use crate::{from_abi_entity, to_abi_entity};

pub(crate) fn fixed_tick(_: &mut HostState, world: &mut World) -> u64 {
    world.resource::<FixedTime>().map_or(0, FixedTime::tick)
}

pub(crate) fn fixed_step_seconds(_: &mut HostState, world: &mut World) -> f32 {
    world
        .resource::<FixedTime>()
        .map_or_else(|| FixedTime::default().step_secs(), FixedTime::step_secs)
}

pub(crate) fn get_local_transform(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: Out<'_, AckeeTransform>,
) -> AckeeStatus {
    match world.get::<Transform>(from_abi_entity(entity)) {
        Some(t) => {
            out.write(to_abi_transform(t));
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn set_local_transform(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    value: AckeeTransform,
) -> AckeeStatus {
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
}

pub(crate) fn get_parent(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> AckeeEntity {
    hierarchy::parent(world, from_abi_entity(entity)).map_or_else(Default::default, to_abi_entity)
}

pub(crate) fn set_parent(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    parent: AckeeEntity,
    keep_world_transform: bool,
) -> AckeeStatus {
    let parent = (parent.generation != 0).then(|| from_abi_entity(parent));
    match hierarchy::set_parent(world, from_abi_entity(entity), parent, keep_world_transform) {
        Ok(()) => ACKEE_OK,
        Err(error) => {
            ackee_core::log::warn!(target: "script", %error, "set_parent failed");
            ACKEE_ERROR
        }
    }
}

pub(crate) fn child_count(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> u32 {
    u32::try_from(hierarchy::children(world, from_abi_entity(entity)).len()).unwrap_or(u32::MAX)
}

pub(crate) fn child_at(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
) -> AckeeEntity {
    hierarchy::children(world, from_abi_entity(entity))
        .get(index as usize)
        .copied()
        .map_or_else(Default::default, to_abi_entity)
}
