//! ABI 1.23 engine functions (Phase 32): the game's clock paused and scaled, the real frame
//! time, and assets preloaded on the I/O workers.
//!
//! The pause and the scale are set on the world's [`Time`] through `ackee_net`'s setters, which
//! refuse both in a network session. A preload is recorded in [`AssetPreloads`]; the engine
//! starts it at the end of the frame and moves its state along as the workers finish. The
//! setters and the preload are refused in a parallel tick, where the world is shared.

use std::ffi::{c_char, c_void};

use ackee_core::Time;
use ackee_scene::{AssetPreloads, PreloadState};
use ackee_script_api::*;

use crate::api::{with_host, with_host_parallel_safe};
use crate::api_gameplay::text;

pub(crate) unsafe extern "C" fn time_set_paused(host: *mut c_void, paused: bool) -> AckeeStatus {
    with_host(
        host,
        ACKEE_ERROR,
        |_, world| match ackee_net::role::set_time_paused(world, paused) {
            true => ACKEE_OK,
            false => ACKEE_ERROR,
        },
    )
}

pub(crate) unsafe extern "C" fn time_set_scale(host: *mut c_void, scale: f32) -> AckeeStatus {
    with_host(
        host,
        ACKEE_ERROR,
        |_, world| match ackee_net::role::set_time_scale(world, scale) {
            true => ACKEE_OK,
            false => ACKEE_ERROR,
        },
    )
}

pub(crate) unsafe extern "C" fn time_real_delta(host: *mut c_void) -> f32 {
    with_host_parallel_safe(host, 0.0, |_, world| {
        world.resource::<Time>().map_or(0.0, Time::real_delta_secs)
    })
}

pub(crate) unsafe extern "C" fn time_paused(host: *mut c_void) -> bool {
    with_host_parallel_safe(host, false, |_, world| {
        world.resource::<Time>().is_some_and(Time::paused)
    })
}

pub(crate) unsafe extern "C" fn time_scale(host: *mut c_void) -> f32 {
    with_host_parallel_safe(host, 1.0, |_, world| {
        world.resource::<Time>().map_or(1.0, Time::scale)
    })
}

pub(crate) unsafe extern "C" fn asset_preload(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return ACKEE_ERROR;
    };
    if ackee_scene::preload::preload_key(path).is_empty() {
        return ACKEE_ERROR;
    }
    with_host(host, ACKEE_ERROR, |_, world| {
        if world.resource::<AssetPreloads>().is_none() {
            world.insert_resource(AssetPreloads::default());
        }
        world
            .resource_mut::<AssetPreloads>()
            .expect("inserted above")
            .request(path);
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn asset_state(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return ACKEE_ASSET_NONE;
    };
    with_host_parallel_safe(host, ACKEE_ASSET_NONE, |_, world| {
        match world
            .resource::<AssetPreloads>()
            .and_then(|preloads| preloads.state(path))
        {
            None => ACKEE_ASSET_NONE,
            Some(PreloadState::Loading) => ACKEE_ASSET_LOADING,
            Some(PreloadState::Ready) => ACKEE_ASSET_READY,
            Some(PreloadState::Failed) => ACKEE_ASSET_FAILED,
        }
    })
}
