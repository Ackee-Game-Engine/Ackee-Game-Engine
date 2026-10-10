//! ABI 1.46 (Phase 65): full-body IK, answered by the engine through [`FullBodyApi`].

use std::ffi::{c_char, c_void};

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;
use crate::{FullBodyApi, ScriptHost, from_abi_entity};

fn with_full_body<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn FullBodyApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::full_body_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

pub(crate) unsafe extern "C" fn fbik_set_effector(
    host: *mut c_void,
    entity: AckeeEntity,
    effector: *const c_char,
    effector_length: usize,
    position: *const AckeeVec3,
    rotation: *const AckeeQuat,
    weight: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(effector) = (unsafe { text(effector, effector_length) }) else {
        return false;
    };
    // SAFETY: the module passes null or a readable vector.
    let Some(position) = (unsafe { position.as_ref() }).map(|v| Vec3::new(v.x, v.y, v.z)) else {
        return false;
    };
    // SAFETY: the module passes null (keep the joint's rotation) or a readable quaternion.
    let rotation = unsafe { rotation.as_ref() }.map(|q| Quat::from_xyzw(q.x, q.y, q.z, q.w));
    with_full_body(host, false, |api, world| {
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

pub(crate) unsafe extern "C" fn fbik_pin_effector(
    host: *mut c_void,
    entity: AckeeEntity,
    effector: *const c_char,
    effector_length: usize,
    weight: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(effector) = (unsafe { text(effector, effector_length) }) else {
        return false;
    };
    with_full_body(host, false, |api, world| {
        api.pin_effector(world, from_abi_entity(entity), effector, weight)
    })
}

pub(crate) unsafe extern "C" fn fbik_clear_effector(
    host: *mut c_void,
    entity: AckeeEntity,
    effector: *const c_char,
    effector_length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(effector) = (unsafe { text(effector, effector_length) }) else {
        return false;
    };
    with_full_body(host, false, |api, world| {
        api.clear_effector(world, from_abi_entity(entity), effector)
    })
}

pub(crate) unsafe extern "C" fn fbik_set_joint(
    host: *mut c_void,
    entity: AckeeEntity,
    joint: *const c_char,
    joint_length: usize,
    stiffness: f32,
    max_degrees: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(joint) = (unsafe { text(joint, joint_length) }) else {
        return false;
    };
    with_full_body(host, false, |api, world| {
        api.set_joint(
            world,
            from_abi_entity(entity),
            joint,
            stiffness,
            max_degrees,
        )
    })
}

pub(crate) unsafe extern "C" fn fbik_set_body(
    host: *mut c_void,
    entity: AckeeEntity,
    body_pull: f32,
    lean: f32,
) -> bool {
    with_full_body(host, false, |api, world| {
        api.set_body(world, from_abi_entity(entity), body_pull, lean)
    })
}

pub(crate) unsafe extern "C" fn fbik_effector_error(
    host: *mut c_void,
    entity: AckeeEntity,
    effector: *const c_char,
    effector_length: usize,
    out: *mut f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(effector) = (unsafe { text(effector, effector_length) }) else {
        return false;
    };
    let error = with_full_body(host, None, |api, world| {
        api.effector_error(world, from_abi_entity(entity), effector)
    });
    match error {
        Some(error) => {
            if !out.is_null() {
                // SAFETY: the module passes a writable float.
                unsafe { out.write(error) };
            }
            true
        }
        None => false,
    }
}
