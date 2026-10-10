//! ABI 1.45 (Phase 64): synths, answered by the engine through [`SynthApi`].

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;
use crate::{ScriptHost, SynthApi};

fn with_synths<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn SynthApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::synth_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

/// # Safety
/// `position` is null or readable.
unsafe fn point(position: *const AckeeVec3) -> Option<[f32; 3]> {
    // SAFETY: the caller's contract.
    unsafe { position.as_ref() }.map(|p| [p.x, p.y, p.z])
}

pub(crate) unsafe extern "C" fn synth_play(
    host: *mut c_void,
    path: *const c_char,
    path_length: usize,
    volume: f32,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, path_length) }) else {
        return 0;
    };
    with_synths(host, None, |api, world| api.play(world, path, volume, None)).unwrap_or(0)
}

pub(crate) unsafe extern "C" fn synth_play_at(
    host: *mut c_void,
    path: *const c_char,
    path_length: usize,
    position: *const AckeeVec3,
    volume: f32,
) -> u32 {
    // SAFETY: the module passes a valid string and a readable point.
    let (Some(path), Some(at)) = (unsafe { text(path, path_length) }, unsafe {
        point(position)
    }) else {
        return 0;
    };
    with_synths(host, None, |api, world| {
        api.play(world, path, volume, Some(at))
    })
    .unwrap_or(0)
}

pub(crate) unsafe extern "C" fn synth_set(
    host: *mut c_void,
    synth: u32,
    parameter: *const c_char,
    parameter_length: usize,
    value: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(parameter) = (unsafe { text(parameter, parameter_length) }) else {
        return false;
    };
    with_synths(host, false, |api, world| {
        api.set(world, synth, parameter, value)
    })
}

pub(crate) unsafe extern "C" fn synth_get(
    host: *mut c_void,
    synth: u32,
    parameter: *const c_char,
    parameter_length: usize,
    out: *mut f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(parameter) = (unsafe { text(parameter, parameter_length) }) else {
        return false;
    };
    match with_synths(host, None, |api, world| api.get(world, synth, parameter)) {
        Some(value) => {
            if !out.is_null() {
                // SAFETY: the module passes a writable float.
                unsafe { out.write(value) };
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn synth_trigger(
    host: *mut c_void,
    synth: u32,
    trigger: *const c_char,
    trigger_length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(trigger) = (unsafe { text(trigger, trigger_length) }) else {
        return false;
    };
    with_synths(host, false, |api, world| api.trigger(world, synth, trigger))
}

pub(crate) unsafe extern "C" fn synth_set_position(
    host: *mut c_void,
    synth: u32,
    position: *const AckeeVec3,
) -> bool {
    // SAFETY: the module passes a readable point.
    let Some(at) = (unsafe { point(position) }) else {
        return false;
    };
    with_synths(host, false, |api, world| api.set_position(world, synth, at))
}

pub(crate) unsafe extern "C" fn synth_stop(host: *mut c_void, synth: u32, seconds: f32) -> bool {
    with_synths(host, false, |api, world| api.stop(world, synth, seconds))
}

pub(crate) unsafe extern "C" fn synth_playing(host: *mut c_void, synth: u32) -> bool {
    with_synths(host, false, |api, world| api.playing(world, synth))
}
