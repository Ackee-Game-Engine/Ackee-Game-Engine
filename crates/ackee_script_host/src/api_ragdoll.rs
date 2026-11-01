//! ABI 1.6 engine functions: ragdoll control.

use crate::api::HostState;
use ackee_abi_core::{OptOut, Out};
use ackee_ecs::World;

use ackee_physics::{LayerMask, Physics};
use ackee_ragdoll::{Ragdoll, RagdollMode};
use ackee_scene::Transform;
use ackee_script_api::*;

use crate::api::to_abi_transform;
use crate::api_gameplay::vec3_of;
use crate::api_physics::raycast_into;
use crate::from_abi_entity;

/// Runs an operation on the entity's ragdoll; `ACKEE_ERROR` without one.
fn ragdoll_op(
    world: &mut World,
    entity: AckeeEntity,
    op: impl FnOnce(&mut Ragdoll) -> bool,
) -> AckeeStatus {
    let ok = world
        .get_mut::<Ragdoll>(from_abi_entity(entity))
        .is_some_and(op);
    if ok { ACKEE_OK } else { ACKEE_ERROR }
}

fn mode_constant(mode: &RagdollMode) -> u32 {
    match mode {
        RagdollMode::Kinematic => ACKEE_RAGDOLL_KINEMATIC,
        RagdollMode::Dynamic => ACKEE_RAGDOLL_DYNAMIC,
        RagdollMode::Powered => ACKEE_RAGDOLL_POWERED,
        RagdollMode::Partial { .. } => ACKEE_RAGDOLL_PARTIAL,
    }
}

pub(crate) fn ragdoll_set_mode(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    mode: u32,
    root_bone: Option<&str>,
    blend_seconds: f32,
) -> AckeeStatus {
    let root_bone = root_bone.unwrap_or("");
    let mode = match mode {
        ACKEE_RAGDOLL_KINEMATIC => RagdollMode::Kinematic,
        ACKEE_RAGDOLL_DYNAMIC => RagdollMode::Dynamic,
        ACKEE_RAGDOLL_POWERED => RagdollMode::Powered,
        ACKEE_RAGDOLL_PARTIAL if !root_bone.is_empty() => RagdollMode::Partial {
            root_bone: root_bone.to_owned(),
        },
        _ => return ACKEE_ERROR,
    };
    ragdoll_op(world, entity, |ragdoll| {
        if let RagdollMode::Partial { root_bone } = &mode
            && ragdoll.bone_index(root_bone).is_none()
        {
            return false;
        }
        ragdoll.set_mode(mode, blend_seconds);
        true
    })
}

pub(crate) fn ragdoll_get_state(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: Out<'_, AckeeRagdollState>,
) -> AckeeStatus {
    let Some(ragdoll) = world.get::<Ragdoll>(from_abi_entity(entity)) else {
        return ACKEE_ERROR;
    };
    let state = AckeeRagdollState {
        mode: mode_constant(ragdoll.mode()),
        bone_count: u32::try_from(ragdoll.bone_names().count()).unwrap_or(u32::MAX),
        blend: ragdoll.blend(),
        getting_up: ragdoll.is_getting_up(),
    };
    out.write(state);
    ACKEE_OK
}

pub(crate) fn ragdoll_apply_impulse(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    bone: u32,
    impulse: AckeeVec3,
    point: AckeeVec3,
) -> AckeeStatus {
    let (impulse, point) = (vec3_of(impulse), vec3_of(point));
    ragdoll_op(world, entity, |ragdoll| {
        let bone = bone as usize;
        if bone >= ragdoll.bone_names().count() {
            return false;
        }
        ragdoll.apply_impulse(bone, impulse, point);
        true
    })
}

pub(crate) fn ragdoll_set_strength(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    strength: f32,
    balance: f32,
) -> AckeeStatus {
    if !strength.is_finite() || !balance.is_finite() {
        return ACKEE_ERROR;
    }
    ragdoll_op(world, entity, |ragdoll| {
        ragdoll.strength = strength.clamp(0.0, 1.0);
        ragdoll.balance = balance.clamp(0.0, 1.0);
        true
    })
}

pub(crate) fn ragdoll_get_bone_transform(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    bone: u32,
    out: Out<'_, AckeeTransform>,
) -> AckeeStatus {
    let pose = world
        .get::<Ragdoll>(from_abi_entity(entity))
        .filter(|r| r.is_built())
        .and_then(|r| r.bone_transform(bone as usize));
    match pose {
        Some((translation, rotation)) => {
            let transform = Transform {
                translation,
                rotation,
                ..Default::default()
            };
            out.write(to_abi_transform(&transform));
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn ragdoll_bone_index(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
) -> i32 {
    world
        .get::<Ragdoll>(from_abi_entity(entity))
        .and_then(|r| r.bone_index(name))
        .and_then(|i| i32::try_from(i).ok())
        .unwrap_or(-1)
}

pub(crate) fn ragdoll_get_up(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    seconds: f32,
) -> AckeeStatus {
    if !seconds.is_finite() {
        return ACKEE_ERROR;
    }
    ragdoll_op(world, entity, |ragdoll| {
        ragdoll.get_up(seconds);
        true
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn raycast_bone(
    _: &mut HostState,
    world: &mut World,
    origin: AckeeVec3,
    direction: AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: u32,
    out: OptOut<'_, AckeeRayHit>,
    out_bone: OptOut<'_, i32>,
) -> bool {
    let origin = crate::api_gameplay::vec3_of(origin);
    let direction = crate::api_gameplay::vec3_of(direction);
    // The bone comes from the same query the hit does.
    let bone = world.resource::<Physics>().and_then(|p| {
        let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
        p.raycast_layers(origin, direction, max_distance, exclude, LayerMask(mask))
            .map(|hit| hit.bone)
    });
    let Some(bone) = bone else {
        return false;
    };
    out_bone.set(bone.map_or(-1, i32::from));
    raycast_into(
        world,
        origin,
        direction,
        max_distance,
        exclude,
        LayerMask(mask),
        &out,
    )
}
