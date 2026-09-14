//! ABI 1.6 engine functions: ragdoll control.

use std::ffi::{c_char, c_void};

use ackee_physics::{LayerMask, Physics};
use ackee_ragdoll::{Ragdoll, RagdollMode};
use ackee_scene::Transform;
use ackee_script_api::*;

use crate::api::{to_abi_transform, with_host};
use crate::api_gameplay::{text, vec3};
use crate::api_physics::raycast_into;
use crate::from_abi_entity;

/// Runs an operation on the entity's ragdoll; `ACKEE_ERROR` without one.
fn ragdoll_op(
    host: *mut c_void,
    entity: AckeeEntity,
    op: impl FnOnce(&mut Ragdoll) -> bool,
) -> AckeeStatus {
    with_host(host, ACKEE_ERROR, |_, world| {
        let ok = world
            .get_mut::<Ragdoll>(from_abi_entity(entity))
            .is_some_and(op);
        if ok { ACKEE_OK } else { ACKEE_ERROR }
    })
}

fn mode_constant(mode: &RagdollMode) -> u32 {
    match mode {
        RagdollMode::Kinematic => ACKEE_RAGDOLL_KINEMATIC,
        RagdollMode::Dynamic => ACKEE_RAGDOLL_DYNAMIC,
        RagdollMode::Powered => ACKEE_RAGDOLL_POWERED,
        RagdollMode::Partial { .. } => ACKEE_RAGDOLL_PARTIAL,
    }
}

pub(crate) unsafe extern "C" fn ragdoll_set_mode(
    host: *mut c_void,
    entity: AckeeEntity,
    mode: u32,
    root_bone: *const c_char,
    root_bone_length: usize,
    blend_seconds: f32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string (or null with length 0).
    let root_bone = unsafe { text(root_bone, root_bone_length) }.unwrap_or("");
    let mode = match mode {
        ACKEE_RAGDOLL_KINEMATIC => RagdollMode::Kinematic,
        ACKEE_RAGDOLL_DYNAMIC => RagdollMode::Dynamic,
        ACKEE_RAGDOLL_POWERED => RagdollMode::Powered,
        ACKEE_RAGDOLL_PARTIAL if !root_bone.is_empty() => RagdollMode::Partial {
            root_bone: root_bone.to_owned(),
        },
        _ => return ACKEE_ERROR,
    };
    ragdoll_op(host, entity, |ragdoll| {
        if let RagdollMode::Partial { root_bone } = &mode
            && ragdoll.bone_index(root_bone).is_none()
        {
            return false;
        }
        ragdoll.set_mode(mode, blend_seconds);
        true
    })
}

pub(crate) unsafe extern "C" fn ragdoll_get_state(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeRagdollState,
) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        let Some(ragdoll) = world.get::<Ragdoll>(from_abi_entity(entity)) else {
            return ACKEE_ERROR;
        };
        let state = AckeeRagdollState {
            mode: mode_constant(ragdoll.mode()),
            bone_count: u32::try_from(ragdoll.bone_names().count()).unwrap_or(u32::MAX),
            blend: ragdoll.blend(),
            getting_up: ragdoll.is_getting_up(),
        };
        // SAFETY: `out` is non-null and writable (module contract).
        unsafe { out.write(state) };
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn ragdoll_apply_impulse(
    host: *mut c_void,
    entity: AckeeEntity,
    bone: u32,
    impulse: *const AckeeVec3,
    point: *const AckeeVec3,
) -> AckeeStatus {
    // SAFETY: the module passes null or readable vectors.
    let (Some(impulse), Some(point)) = (unsafe { vec3(impulse) }, unsafe { vec3(point) }) else {
        return ACKEE_ERROR;
    };
    ragdoll_op(host, entity, |ragdoll| {
        let bone = bone as usize;
        if bone >= ragdoll.bone_names().count() {
            return false;
        }
        ragdoll.apply_impulse(bone, impulse, point);
        true
    })
}

pub(crate) unsafe extern "C" fn ragdoll_set_strength(
    host: *mut c_void,
    entity: AckeeEntity,
    strength: f32,
    balance: f32,
) -> AckeeStatus {
    if !strength.is_finite() || !balance.is_finite() {
        return ACKEE_ERROR;
    }
    ragdoll_op(host, entity, |ragdoll| {
        ragdoll.strength = strength.clamp(0.0, 1.0);
        ragdoll.balance = balance.clamp(0.0, 1.0);
        true
    })
}

pub(crate) unsafe extern "C" fn ragdoll_get_bone_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    bone: u32,
    out: *mut AckeeTransform,
) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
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
                // SAFETY: `out` is non-null and writable (module contract).
                unsafe { out.write(to_abi_transform(&transform)) };
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn ragdoll_bone_index(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
) -> i32 {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return -1;
    };
    with_host(host, -1, |_, world| {
        world
            .get::<Ragdoll>(from_abi_entity(entity))
            .and_then(|r| r.bone_index(name))
            .and_then(|i| i32::try_from(i).ok())
            .unwrap_or(-1)
    })
}

pub(crate) unsafe extern "C" fn ragdoll_get_up(
    host: *mut c_void,
    entity: AckeeEntity,
    seconds: f32,
) -> AckeeStatus {
    if !seconds.is_finite() {
        return ACKEE_ERROR;
    }
    ragdoll_op(host, entity, |ragdoll| {
        ragdoll.get_up(seconds);
        true
    })
}

pub(crate) unsafe extern "C" fn raycast_bone(
    host: *mut c_void,
    origin: *const AckeeVec3,
    direction: *const AckeeVec3,
    max_distance: f32,
    exclude: AckeeEntity,
    mask: u32,
    out: *mut AckeeRayHit,
    out_bone: *mut i32,
) -> bool {
    // SAFETY: the module passes null or readable vectors.
    let (Some(origin), Some(direction)) = (unsafe { vec3(origin) }, unsafe { vec3(direction) })
    else {
        return false;
    };
    with_host(host, false, |_, world| {
        // The bone comes from the same query the hit does.
        let bone = world.resource::<Physics>().and_then(|p| {
            let exclude = (exclude.generation != 0).then(|| from_abi_entity(exclude));
            p.raycast_layers(origin, direction, max_distance, exclude, LayerMask(mask))
                .map(|hit| hit.bone)
        });
        let Some(bone) = bone else {
            return false;
        };
        if !out_bone.is_null() {
            // SAFETY: `out_bone` is non-null and writable (module contract).
            unsafe { out_bone.write(bone.map_or(-1, i32::from)) };
        }
        raycast_into(
            world,
            origin,
            direction,
            max_distance,
            exclude,
            LayerMask(mask),
            out,
        )
    })
}
