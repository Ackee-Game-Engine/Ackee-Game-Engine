//! ABI 1.23 engine functions (Phase 32): the game's clock paused and scaled, the real frame
//! time, and assets preloaded on the I/O workers.
//!
//! The pause and the scale are set on the world's [`Time`] through `ackee_net`'s setters, which
//! refuse both in a network session. A preload is recorded in [`AssetPreloads`]; the engine
//! starts it at the end of the frame and moves its state along as the workers finish. The
//! setters and the preload are refused in a parallel tick, where the world is shared.

use crate::api::HostState;
use ackee_ecs::World;

use ackee_core::Time;
use ackee_scene::{AssetPreloads, PreloadState};
use ackee_script_api::*;

pub(crate) fn time_set_paused(_: &mut HostState, world: &mut World, paused: bool) -> AckeeStatus {
    match ackee_net::role::set_time_paused(world, paused) {
        true => ACKEE_OK,
        false => ACKEE_ERROR,
    }
}

pub(crate) fn time_set_scale(_: &mut HostState, world: &mut World, scale: f32) -> AckeeStatus {
    match ackee_net::role::set_time_scale(world, scale) {
        true => ACKEE_OK,
        false => ACKEE_ERROR,
    }
}

pub(crate) fn time_real_delta(_: &mut HostState, world: &mut World) -> f32 {
    world.resource::<Time>().map_or(0.0, Time::real_delta_secs)
}

pub(crate) fn time_paused(_: &mut HostState, world: &mut World) -> bool {
    world.resource::<Time>().is_some_and(Time::paused)
}

pub(crate) fn time_scale(_: &mut HostState, world: &mut World) -> f32 {
    world.resource::<Time>().map_or(1.0, Time::scale)
}

pub(crate) fn asset_preload(_: &mut HostState, world: &mut World, path: &str) -> AckeeStatus {
    if ackee_scene::preload::preload_key(path).is_empty() {
        return ACKEE_ERROR;
    }
    if world.resource::<AssetPreloads>().is_none() {
        world.insert_resource(AssetPreloads::default());
    }
    world
        .resource_mut::<AssetPreloads>()
        .expect("inserted above")
        .request(path);
    ACKEE_OK
}

pub(crate) fn asset_state(_: &mut HostState, world: &mut World, path: &str) -> u32 {
    match world
        .resource::<AssetPreloads>()
        .and_then(|preloads| preloads.state(path))
    {
        None => ACKEE_ASSET_NONE,
        Some(PreloadState::Loading) => ACKEE_ASSET_LOADING,
        Some(PreloadState::Ready) => ACKEE_ASSET_READY,
        Some(PreloadState::Failed) => ACKEE_ASSET_FAILED,
    }
}
