//! ABI 1.51 engine functions (Phase 81): cinematics from gameplay -- pausing, seeking, binding
//! and one shot of the sequences ABI 1.28's `sequence_play` starts (the same handles), the fade
//! a sequence lays over the frame, cinematic rigs and the take recorder.
//!
//! Each goes through the [`ActionApi`](crate::ActionApi) the engine installs, as the ABI 1.28
//! calls do; without one, every call answers as for a game with none of them.

use ackee_abi_core::Texts;
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::HostState;
use crate::api_action::with_actions;
use crate::from_abi_entity;

pub(crate) fn sequence_pause(
    state: &mut HostState,
    world: &mut World,
    handle: u32,
    paused: bool,
) -> bool {
    with_actions(state, world, false, |api, world| {
        api.sequence_pause(world, handle, paused)
    })
}

pub(crate) fn sequence_seek(
    state: &mut HostState,
    world: &mut World,
    handle: u32,
    seconds: f32,
) -> bool {
    if !seconds.is_finite() || seconds < 0.0 {
        return false;
    }
    with_actions(state, world, false, |api, world| {
        api.sequence_seek(world, handle, seconds)
    })
}

pub(crate) fn sequence_bind(
    state: &mut HostState,
    world: &mut World,
    handle: u32,
    path: &str,
    entity: AckeeEntity,
) -> bool {
    let entity = from_abi_entity(entity);
    if path.is_empty() || !world.is_alive(entity) {
        return false;
    }
    with_actions(state, world, false, |api, world| {
        api.sequence_bind(world, handle, path, entity)
    })
}

pub(crate) fn sequence_play_shot(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    shot: &str,
) -> u32 {
    if path.is_empty() || shot.is_empty() {
        return 0;
    }
    with_actions(state, world, 0, |api, world| {
        api.sequence_play_shot(world, path, shot)
    })
}

pub(crate) fn sequence_fade(state: &mut HostState, world: &mut World) -> f32 {
    with_actions(state, world, 0.0, |api, world| api.screen_fade(world))
}

pub(crate) fn cine_camera_set(
    state: &mut HostState,
    world: &mut World,
    camera: AckeeEntity,
    control: u32,
    value: f32,
) -> bool {
    if !value.is_finite() {
        return false;
    }
    with_actions(state, world, false, |api, world| {
        api.cine_camera_set(world, from_abi_entity(camera), control, value)
    })
}

pub(crate) fn cine_camera_get(
    state: &mut HostState,
    world: &mut World,
    camera: AckeeEntity,
    control: u32,
) -> f32 {
    with_actions(state, world, f32::NAN, |api, world| {
        api.cine_camera_get(world, from_abi_entity(camera), control)
            .unwrap_or(f32::NAN)
    })
}

pub(crate) fn cine_camera_look_at(
    state: &mut HostState,
    world: &mut World,
    camera: AckeeEntity,
    target: &str,
    lag: f32,
) -> bool {
    if !lag.is_finite() || lag < 0.0 {
        return false;
    }
    with_actions(state, world, false, |api, world| {
        api.cine_look_at(world, from_abi_entity(camera), target, lag)
    })
}

pub(crate) fn cine_camera_focus_on(
    state: &mut HostState,
    world: &mut World,
    camera: AckeeEntity,
    target: &str,
    offset: f32,
    lag: f32,
) -> bool {
    if !offset.is_finite() || !lag.is_finite() || lag < 0.0 {
        return false;
    }
    with_actions(state, world, false, |api, world| {
        api.cine_focus_on(world, from_abi_entity(camera), target, offset, lag)
    })
}

pub(crate) fn take_record_start(state: &mut HostState, world: &mut World, targets: Texts) -> bool {
    let paths: Option<Vec<String>> = (0..targets.len())
        .map(|i| targets.get(i).map(str::to_owned))
        .collect();
    match paths {
        Some(paths) => start_take(state, world, paths),
        None => false,
    }
}

/// [`take_record_start`] over paths already read (the graph node's way in): none records every
/// named top-level entity.
pub(crate) fn start_take(state: &mut HostState, world: &mut World, paths: Vec<String>) -> bool {
    let targets = (!paths.is_empty()).then_some(paths);
    with_actions(state, world, false, |api, world| {
        api.take_record_start(world, targets)
    })
}

pub(crate) fn take_record_stop(state: &mut HostState, world: &mut World, path: &str) -> bool {
    with_actions(state, world, false, |api, world| {
        api.take_record_stop(world, path)
    })
}
