//! ABI 1.51 engine functions (Phases 88c, 88d and 88e, ADR 0109): replication groups,
//! dormancy, spectators, network replays and anti-cheat.
//!
//! Groups and dormancy are components of `ackee_net` ([`NetGroups`], [`Dormant`]) on a
//! replicated entity, set here. What needs the running session (a client's groups, spectators,
//! recording and playing replays, the anti-cheat service) goes through the
//! [`crate::ConnectionApi`] the engine installs; without one every call answers as for a game
//! with no session.

use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;
use ackee_net::{Dormant, NetGroups, Replicated};
use ackee_script_api::*;

use crate::api::HostState;
use crate::{ScriptHost, from_abi_entity};

pub(crate) fn connection(state: &HostState) -> Option<&dyn crate::ConnectionApi> {
    state.script_host().and_then(ScriptHost::connection_api)
}

/// The entity, when it is live and replicated.
fn replicated(world: &World, entity: AckeeEntity) -> Option<ackee_ecs::Entity> {
    let entity = from_abi_entity(entity);
    (world.is_alive(entity) && world.get::<Replicated>(entity).is_some()).then_some(entity)
}

pub(crate) fn net_set_groups(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    groups: u64,
) -> bool {
    let Some(entity) = replicated(world, entity) else {
        return false;
    };
    if groups == 0 {
        world.remove::<NetGroups>(entity);
        true
    } else {
        world.insert(entity, NetGroups(groups)).is_ok()
    }
}

pub(crate) fn net_groups(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> u64 {
    let entity = from_abi_entity(entity);
    world.get::<NetGroups>(entity).map_or(0, |groups| groups.0)
}

pub(crate) fn net_set_client_groups(
    state: &mut HostState,
    world: &mut World,
    client: u32,
    groups: u64,
) -> bool {
    connection(state).is_some_and(|api| api.set_client_groups(world, client, groups))
}

pub(crate) fn net_set_dormant(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    dormant: bool,
) -> bool {
    let Some(entity) = replicated(world, entity) else {
        return false;
    };
    match (dormant, world.get::<Dormant>(entity).is_some()) {
        (true, false) => world.insert(entity, Dormant::default()).is_ok(),
        (false, true) => world.remove::<Dormant>(entity).is_some(),
        _ => true,
    }
}

pub(crate) fn net_flush_dormancy(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    let entity = from_abi_entity(entity);
    match world.get_mut::<Dormant>(entity) {
        Some(dormant) => {
            dormant.flush();
            true
        }
        None => false,
    }
}

pub(crate) fn net_set_spectator(
    state: &mut HostState,
    world: &mut World,
    client: u32,
    on: bool,
) -> bool {
    connection(state).is_some_and(|api| api.set_spectator(world, client, on))
}

pub(crate) fn net_record_start(
    state: &mut HostState,
    world: &mut World,
    keyframe_ticks: u32,
    window_ticks: u32,
) -> bool {
    connection(state).is_some_and(|api| api.record_start(world, keyframe_ticks, window_ticks))
}

pub(crate) fn net_record_save(state: &mut HostState, world: &mut World, path: &str) -> bool {
    connection(state).is_some_and(|api| api.record_save(world, path))
}

pub(crate) fn net_replay_start(state: &mut HostState, world: &mut World, path: &str) -> bool {
    connection(state).is_some_and(|api| api.replay_start(world, path))
}

pub(crate) fn net_replay_seek(state: &mut HostState, world: &mut World, tick: u64) -> bool {
    connection(state).is_some_and(|api| api.replay_seek(world, tick))
}

pub(crate) fn net_replay_set_speed(state: &mut HostState, world: &mut World, speed: f32) {
    let speed = if speed.is_finite() {
        speed.max(0.0)
    } else {
        0.0
    };
    if let Some(api) = connection(state) {
        api.replay_set_speed(world, speed);
    }
}

pub(crate) fn net_replay_stop(state: &mut HostState, world: &mut World) {
    if let Some(api) = connection(state) {
        api.replay_stop(world);
    }
}

/// Where the playing replay is, through the engine's bridge.
pub(crate) fn replay_state(state: &mut HostState, world: &mut World) -> Option<AckeeReplayState> {
    connection(state)?.replay_state(world)
}

pub(crate) fn net_replay_state(
    state: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeeReplayState>,
) -> bool {
    match replay_state(state, world) {
        Some(playing) => {
            out.set(playing);
            true
        }
        None => false,
    }
}

pub(crate) fn net_anti_cheat_violation(
    state: &mut HostState,
    world: &mut World,
    out: TextOut<'_>,
) -> usize {
    connection(state)
        .and_then(|api| api.anti_cheat_violation(world))
        .map_or(0, |why| out.put(&why))
}
