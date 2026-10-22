//! ABI 1.42 (Phase 61): voice chat and what happened to the connections, answered by the
//! engine through [`ConnectionApi`].

use std::ffi::c_void;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::{ConnectionApi, ScriptHost};

fn with_connection<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn ConnectionApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::connection_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

pub(crate) unsafe extern "C" fn voice_set_mode(host: *mut c_void, mode: u32) -> bool {
    with_connection(host, false, |api, world| api.voice_set_mode(world, mode))
}

pub(crate) unsafe extern "C" fn voice_set_push_to_talk(host: *mut c_void, held: bool) {
    with_connection(host, (), |api, world| {
        api.voice_set_push_to_talk(world, held);
    });
}

pub(crate) unsafe extern "C" fn voice_set_muted(host: *mut c_void, muted: bool) {
    with_connection(host, (), |api, world| api.voice_set_muted(world, muted));
}

pub(crate) unsafe extern "C" fn voice_mute_player(host: *mut c_void, client: u32, muted: bool) {
    with_connection(host, (), |api, world| {
        api.voice_mute_player(world, client, muted);
    });
}

pub(crate) unsafe extern "C" fn voice_set_volume(host: *mut c_void, client: u32, volume: f32) {
    with_connection(host, (), |api, world| {
        api.voice_set_volume(world, client, volume);
    });
}

pub(crate) unsafe extern "C" fn voice_set_range(host: *mut c_void, metres: f32) {
    let range = (metres.is_finite() && metres > 0.0).then_some(metres);
    with_connection(host, (), |api, world| api.voice_set_range(world, range));
}

pub(crate) unsafe extern "C" fn voice_talking(host: *mut c_void, client: u32) -> bool {
    with_connection(host, false, |api, world| api.voice_talking(world, client))
}

pub(crate) unsafe extern "C" fn voice_sending(host: *mut c_void) -> bool {
    with_connection(host, false, |api, world| api.voice_sending(world))
}

pub(crate) unsafe extern "C" fn net_connection_events(
    host: *mut c_void,
    out: *mut AckeeConnectionEvent,
    capacity: u32,
) -> u32 {
    let events = with_connection(host, Vec::new(), |api, world| api.connection_events(world));
    if !out.is_null() {
        for (i, &(kind, client, new_client)) in events.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module gives room for `capacity` events.
            unsafe {
                out.add(i).write(AckeeConnectionEvent {
                    kind,
                    client,
                    new_client,
                });
            }
        }
    }
    events.len() as u32
}

pub(crate) unsafe extern "C" fn net_reconnecting(host: *mut c_void) -> bool {
    with_connection(host, false, |api, world| api.reconnecting(world))
}
