//! ABI 1.45 (Phase 64): synths, answered by the engine through [`SynthApi`].

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{ScriptHost, SynthApi};

fn with_synths<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn SynthApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::synth_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

fn point(p: AckeeVec3) -> [f32; 3] {
    [p.x, p.y, p.z]
}

pub(crate) fn synth_play(state: &mut HostState, world: &mut World, path: &str, volume: f32) -> u32 {
    with_synths(state, world, None, |api, world| {
        api.play(world, path, volume, None)
    })
    .unwrap_or(0)
}

pub(crate) fn synth_play_at(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    position: AckeeVec3,
    volume: f32,
) -> u32 {
    with_synths(state, world, None, |api, world| {
        api.play(world, path, volume, Some(point(position)))
    })
    .unwrap_or(0)
}

pub(crate) fn synth_set(
    state: &mut HostState,
    world: &mut World,
    synth: u32,
    parameter: &str,
    value: f32,
) -> bool {
    with_synths(state, world, false, |api, world| {
        api.set(world, synth, parameter, value)
    })
}

pub(crate) fn synth_get(
    state: &mut HostState,
    world: &mut World,
    synth: u32,
    parameter: &str,
    out: OptOut<'_, f32>,
) -> bool {
    match with_synths(state, world, None, |api, world| {
        api.get(world, synth, parameter)
    }) {
        Some(value) => {
            out.set(value);
            true
        }
        None => false,
    }
}

pub(crate) fn synth_trigger(
    state: &mut HostState,
    world: &mut World,
    synth: u32,
    trigger: &str,
) -> bool {
    with_synths(state, world, false, |api, world| {
        api.trigger(world, synth, trigger)
    })
}

pub(crate) fn synth_set_position(
    state: &mut HostState,
    world: &mut World,
    synth: u32,
    position: AckeeVec3,
) -> bool {
    with_synths(state, world, false, |api, world| {
        api.set_position(world, synth, point(position))
    })
}

pub(crate) fn synth_stop(
    state: &mut HostState,
    world: &mut World,
    synth: u32,
    seconds: f32,
) -> bool {
    with_synths(state, world, false, |api, world| {
        api.stop(world, synth, seconds)
    })
}

pub(crate) fn synth_playing(state: &mut HostState, world: &mut World, synth: u32) -> bool {
    with_synths(state, world, false, |api, world| api.playing(world, synth))
}
