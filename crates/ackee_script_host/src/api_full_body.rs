//! ABI 1.46 (Phase 65): full-body IK, answered by the engine through [`FullBodyApi`].

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_script_api::*;

use crate::{FullBodyApi, ScriptHost, from_abi_entity};

fn with_full_body<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn FullBodyApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::full_body_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

pub(crate) fn fbik_set_effector(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    effector: &str,
    position: AckeeVec3,
    rotation: Option<AckeeQuat>,
    weight: f32,
) -> bool {
    let position = Vec3::new(position.x, position.y, position.z);
    let rotation = rotation.map(|q| Quat::from_xyzw(q.x, q.y, q.z, q.w));
    with_full_body(state, world, false, |api, world| {
        api.set_effector(
            world,
            from_abi_entity(entity),
            effector,
            position,
            rotation,
            weight,
        )
    })
}

pub(crate) fn fbik_pin_effector(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    effector: &str,
    weight: f32,
) -> bool {
    with_full_body(state, world, false, |api, world| {
        api.pin_effector(world, from_abi_entity(entity), effector, weight)
    })
}

pub(crate) fn fbik_clear_effector(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    effector: &str,
) -> bool {
    with_full_body(state, world, false, |api, world| {
        api.clear_effector(world, from_abi_entity(entity), effector)
    })
}

pub(crate) fn fbik_set_joint(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    joint: &str,
    stiffness: f32,
    max_degrees: f32,
) -> bool {
    with_full_body(state, world, false, |api, world| {
        api.set_joint(
            world,
            from_abi_entity(entity),
            joint,
            stiffness,
            max_degrees,
        )
    })
}

pub(crate) fn fbik_set_body(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    body_pull: f32,
    lean: f32,
) -> bool {
    with_full_body(state, world, false, |api, world| {
        api.set_body(world, from_abi_entity(entity), body_pull, lean)
    })
}

pub(crate) fn fbik_effector_error(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    effector: &str,
    out: OptOut<'_, f32>,
) -> bool {
    let error = with_full_body(state, world, None, |api, world| {
        api.effector_error(world, from_abi_entity(entity), effector)
    });
    match error {
        Some(error) => {
            out.set(error);
            true
        }
        None => false,
    }
}
