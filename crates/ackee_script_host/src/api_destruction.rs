//! ABI 1.43 (Phase 62): destruction and soft bodies, answered by the engine through
//! [`DestructionApi`].

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{DestructionApi, ScriptHost, from_abi_entity};

fn with_destruction<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn DestructionApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::destruction_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

fn v3(v: AckeeVec3) -> [f32; 3] {
    [v.x, v.y, v.z]
}

pub(crate) fn destruction_damage_at(
    state: &mut HostState,
    world: &mut World,
    point: AckeeVec3,
    radius: f32,
    amount: f32,
) -> u32 {
    with_destruction(state, world, 0, |api, world| {
        api.damage(world, None, v3(point), radius, amount)
    })
}

pub(crate) fn destructible_damage(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    point: AckeeVec3,
    radius: f32,
    amount: f32,
) -> u32 {
    with_destruction(state, world, 0, |api, world| {
        api.damage(
            world,
            Some(from_abi_entity(entity)),
            v3(point),
            radius,
            amount,
        )
    })
}

pub(crate) fn destructible_shatter(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    with_destruction(state, world, 0, |api, world| {
        api.shatter(world, from_abi_entity(entity))
    })
}

pub(crate) fn destructible_state(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeDestructibleState>,
) -> bool {
    let found = with_destruction(state, world, None, |api, world| {
        api.state(world, from_abi_entity(entity))
    });
    match found {
        Some([pieces, pieces_off, connections, broken]) => {
            out.set(AckeeDestructibleState {
                pieces,
                pieces_off,
                connections,
                broken,
            });
            true
        }
        None => false,
    }
}

pub(crate) fn destructible_hash(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u64 {
    with_destruction(state, world, 0, |api, world| {
        api.hash(world, from_abi_entity(entity))
    })
}

pub(crate) fn soft_body_impulse(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    point: AckeeVec3,
    radius: f32,
    impulse: AckeeVec3,
) -> bool {
    with_destruction(state, world, false, |api, world| {
        api.soft_impulse(
            world,
            from_abi_entity(entity),
            v3(point),
            radius,
            v3(impulse),
        )
    })
}

pub(crate) fn soft_body_volume(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> f32 {
    with_destruction(state, world, -1.0, |api, world| {
        api.soft_volume(world, from_abi_entity(entity))
            .unwrap_or(-1.0)
    })
}

pub(crate) fn soft_body_set_compliance(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    edge: f32,
    volume: f32,
) -> bool {
    with_destruction(state, world, false, |api, world| {
        api.soft_set_compliance(world, from_abi_entity(entity), edge, volume)
    })
}
