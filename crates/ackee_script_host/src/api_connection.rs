//! ABI 1.42 (Phase 61): voice chat and what happened to the connections, answered by the
//! engine through [`ConnectionApi`].

use crate::api::HostState;
use ackee_abi_core::SliceOut;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{ConnectionApi, ScriptHost};

fn with_connection<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn ConnectionApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::connection_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

pub(crate) fn voice_set_mode(state: &mut HostState, world: &mut World, mode: u32) -> bool {
    with_connection(state, world, false, |api, world| {
        api.voice_set_mode(world, mode)
    })
}

pub(crate) fn voice_set_push_to_talk(state: &mut HostState, world: &mut World, held: bool) {
    with_connection(state, world, (), |api, world| {
        api.voice_set_push_to_talk(world, held);
    })
}

pub(crate) fn voice_set_muted(state: &mut HostState, world: &mut World, muted: bool) {
    with_connection(state, world, (), |api, world| {
        api.voice_set_muted(world, muted)
    })
}

pub(crate) fn voice_mute_player(
    state: &mut HostState,
    world: &mut World,
    client: u32,
    muted: bool,
) {
    with_connection(state, world, (), |api, world| {
        api.voice_mute_player(world, client, muted);
    })
}

pub(crate) fn voice_set_volume(state: &mut HostState, world: &mut World, client: u32, volume: f32) {
    with_connection(state, world, (), |api, world| {
        api.voice_set_volume(world, client, volume);
    })
}

pub(crate) fn voice_set_range(state: &mut HostState, world: &mut World, metres: f32) {
    let range = (metres.is_finite() && metres > 0.0).then_some(metres);
    with_connection(state, world, (), |api, world| {
        api.voice_set_range(world, range)
    })
}

pub(crate) fn voice_talking(state: &mut HostState, world: &mut World, client: u32) -> bool {
    with_connection(state, world, false, |api, world| {
        api.voice_talking(world, client)
    })
}

pub(crate) fn voice_sending(state: &mut HostState, world: &mut World) -> bool {
    with_connection(state, world, false, |api, world| api.voice_sending(world))
}

pub(crate) fn net_connection_events(
    state: &mut HostState,
    world: &mut World,
    out: SliceOut<'_, AckeeConnectionEvent>,
) -> u32 {
    let events = with_connection(state, world, Vec::new(), |api, world| {
        api.connection_events(world)
    });
    out.fill(
        events
            .iter()
            .map(|&(kind, client, new_client)| AckeeConnectionEvent {
                kind,
                client,
                new_client,
            }),
    );
    events.len() as u32
}

pub(crate) fn net_reconnecting(state: &mut HostState, world: &mut World) -> bool {
    with_connection(state, world, false, |api, world| api.reconnecting(world))
}
