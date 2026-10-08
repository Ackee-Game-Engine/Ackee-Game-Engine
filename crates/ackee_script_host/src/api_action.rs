//! ABI 1.28 engine functions (Phase 42): sequences, property clips and montages.
//!
//! Each goes through the [`ActionApi`] the engine installs, because the players behind them
//! live in `ackee_engine`. Without one, every call answers as for a game with none of them:
//! no handle, not playing, unknown.

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;
use crate::{ActionApi, ScriptHost, from_abi_entity};

/// Runs `f` with the action API the engine installed, or answers `default` without one.
fn with_actions<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn ActionApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::action_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

pub(crate) unsafe extern "C" fn sequence_play(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return 0;
    };
    with_actions(host, 0, |api, world| api.sequence_play(world, path))
}

pub(crate) unsafe extern "C" fn sequence_stop(host: *mut c_void, handle: u32) -> bool {
    with_actions(host, false, |api, world| api.sequence_stop(world, handle))
}

pub(crate) unsafe extern "C" fn sequence_time(host: *mut c_void, handle: u32) -> f32 {
    with_actions(host, -1.0, |api, world| {
        api.sequence_time(world, handle).unwrap_or(-1.0)
    })
}

pub(crate) unsafe extern "C" fn montage_play(
    host: *mut c_void,
    entity: AckeeEntity,
    slot: *const c_char,
    slot_length: usize,
    montage: *const c_char,
    montage_length: usize,
    section: *const c_char,
    section_length: usize,
) -> u32 {
    // SAFETY: the module passes valid strings.
    let (Some(slot), Some(montage), Some(section)) = (
        unsafe { text(slot, slot_length) },
        unsafe { text(montage, montage_length) },
        unsafe { text(section, section_length) },
    ) else {
        return 0;
    };
    let section = (!section.is_empty()).then_some(section);
    with_actions(host, 0, |api, world| {
        api.montage_play(world, from_abi_entity(entity), slot, montage, section)
    })
}

pub(crate) unsafe extern "C" fn montage_stop(
    host: *mut c_void,
    entity: AckeeEntity,
    slot: *const c_char,
    slot_length: usize,
    seconds: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(slot) = (unsafe { text(slot, slot_length) }) else {
        return false;
    };
    with_actions(host, false, |api, world| {
        api.montage_stop(world, from_abi_entity(entity), slot, seconds)
    })
}

pub(crate) unsafe extern "C" fn montage_jump(
    host: *mut c_void,
    entity: AckeeEntity,
    slot: *const c_char,
    slot_length: usize,
    section: *const c_char,
    section_length: usize,
) -> bool {
    // SAFETY: the module passes valid strings.
    let (Some(slot), Some(section)) = (unsafe { text(slot, slot_length) }, unsafe {
        text(section, section_length)
    }) else {
        return false;
    };
    with_actions(host, false, |api, world| {
        api.montage_jump(world, from_abi_entity(entity), slot, section)
    })
}

pub(crate) unsafe extern "C" fn montage_state(
    host: *mut c_void,
    entity: AckeeEntity,
    id: u32,
) -> u32 {
    with_actions(host, ACKEE_MONTAGE_UNKNOWN, |api, world| {
        api.montage_state(world, from_abi_entity(entity), id)
    })
}

pub(crate) unsafe extern "C" fn property_clip_play(
    host: *mut c_void,
    entity: AckeeEntity,
    path: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return ACKEE_ERROR;
    };
    with_actions(host, ACKEE_ERROR, |api, world| {
        match api.property_clip_play(world, from_abi_entity(entity), path) {
            true => ACKEE_OK,
            false => ACKEE_ERROR,
        }
    })
}

pub(crate) unsafe extern "C" fn property_clip_stop(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_actions(host, false, |api, world| {
        api.property_clip_stop(world, from_abi_entity(entity))
    })
}
