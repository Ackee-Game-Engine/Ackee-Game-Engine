//! ABI 1.28 engine functions (Phase 42): sequences, property clips and montages.
//!
//! Each goes through the [`ActionApi`] the engine installs, because the players behind them
//! live in `ackee_engine`. Without one, every call answers as for a game with none of them:
//! no handle, not playing, unknown.

use crate::api::HostState;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{ActionApi, ScriptHost, from_abi_entity};

/// Runs `f` with the action API the engine installed, or answers `default` without one.
pub(crate) fn with_actions<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn ActionApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::action_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

pub(crate) fn sequence_play(state: &mut HostState, world: &mut World, path: &str) -> u32 {
    with_actions(state, world, 0, |api, world| api.sequence_play(world, path))
}

pub(crate) fn sequence_stop(state: &mut HostState, world: &mut World, handle: u32) -> bool {
    with_actions(state, world, false, |api, world| {
        api.sequence_stop(world, handle)
    })
}

pub(crate) fn sequence_time(state: &mut HostState, world: &mut World, handle: u32) -> f32 {
    with_actions(state, world, -1.0, |api, world| {
        api.sequence_time(world, handle).unwrap_or(-1.0)
    })
}

pub(crate) fn montage_play(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    slot: &str,
    montage: &str,
    section: &str,
) -> u32 {
    let section = (!section.is_empty()).then_some(section);
    with_actions(state, world, 0, |api, world| {
        api.montage_play(world, from_abi_entity(entity), slot, montage, section)
    })
}

pub(crate) fn montage_stop(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    slot: &str,
    seconds: f32,
) -> bool {
    with_actions(state, world, false, |api, world| {
        api.montage_stop(world, from_abi_entity(entity), slot, seconds)
    })
}

pub(crate) fn montage_jump(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    slot: &str,
    section: &str,
) -> bool {
    with_actions(state, world, false, |api, world| {
        api.montage_jump(world, from_abi_entity(entity), slot, section)
    })
}

pub(crate) fn montage_state(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    id: u32,
) -> u32 {
    with_actions(state, world, ACKEE_MONTAGE_UNKNOWN, |api, world| {
        api.montage_state(world, from_abi_entity(entity), id)
    })
}

pub(crate) fn property_clip_play(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> AckeeStatus {
    with_actions(state, world, ACKEE_ERROR, |api, world| {
        match api.property_clip_play(world, from_abi_entity(entity), path) {
            true => ACKEE_OK,
            false => ACKEE_ERROR,
        }
    })
}

pub(crate) fn property_clip_stop(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    with_actions(state, world, false, |api, world| {
        api.property_clip_stop(world, from_abi_entity(entity))
    })
}
