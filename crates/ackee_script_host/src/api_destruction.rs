//! ABI 1.43 (Phase 62): destruction and soft bodies, answered by the engine through
//! [`DestructionApi`].

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::{DestructionApi, ScriptHost, from_abi_entity};

fn with_destruction<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn DestructionApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::destruction_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

fn v3(v: AckeeVec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

pub(crate) unsafe extern "C" fn destruction_damage_at(
    host: *mut c_void,
    point: AckeeVec3,
    radius: f32,
    amount: f32,
) -> u32 {
    with_destruction(host, 0, |api, world| {
        api.damage(world, None, v3(point), radius, amount)
    })
}

pub(crate) unsafe extern "C" fn destructible_damage(
    host: *mut c_void,
    entity: AckeeEntity,
    point: AckeeVec3,
    radius: f32,
    amount: f32,
) -> u32 {
    with_destruction(host, 0, |api, world| {
        api.damage(
            world,
            Some(from_abi_entity(entity)),
            v3(point),
            radius,
            amount,
        )
    })
}

pub(crate) unsafe extern "C" fn destructible_shatter(
    host: *mut c_void,
    entity: AckeeEntity,
) -> u32 {
    with_destruction(host, 0, |api, world| {
        api.shatter(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn destructible_state(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeDestructibleState,
) -> bool {
    let state = with_destruction(host, None, |api, world| {
        api.state(world, from_abi_entity(entity))
    });
    match state {
        Some([pieces, pieces_off, connections, broken]) => {
            if !out.is_null() {
                // SAFETY: the module passes a writable state.
                unsafe {
                    out.write(AckeeDestructibleState {
                        pieces,
                        pieces_off,
                        connections,
                        broken,
                    });
                }
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn destructible_hash(host: *mut c_void, entity: AckeeEntity) -> u64 {
    with_destruction(host, 0, |api, world| {
        api.hash(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn soft_body_impulse(
    host: *mut c_void,
    entity: AckeeEntity,
    point: AckeeVec3,
    radius: f32,
    impulse: AckeeVec3,
) -> bool {
    with_destruction(host, false, |api, world| {
        api.soft_impulse(
            world,
            from_abi_entity(entity),
            v3(point),
            radius,
            v3(impulse),
        )
    })
}

pub(crate) unsafe extern "C" fn soft_body_volume(host: *mut c_void, entity: AckeeEntity) -> f32 {
    with_destruction(host, -1.0, |api, world| {
        api.soft_volume(world, from_abi_entity(entity))
            .unwrap_or(-1.0)
    })
}

pub(crate) unsafe extern "C" fn soft_body_set_compliance(
    host: *mut c_void,
    entity: AckeeEntity,
    edge: f32,
    volume: f32,
) -> bool {
    with_destruction(host, false, |api, world| {
        api.soft_set_compliance(world, from_abi_entity(entity), edge, volume)
    })
}
