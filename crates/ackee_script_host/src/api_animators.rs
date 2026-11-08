//! ABI 1.51 engine functions (Phase 80, ADR 0112): what an entity's animation graph worked out
//! on its last tick (curves, notify states, the first motion-matching node's choice), linked
//! layers, warping root motion onto a target, and whether an entity can play a clip.
//!
//! The graph calls go through the [`CharacterApi`](crate::CharacterApi) the engine installs, as
//! ABI 1.14's do, with its default answers (none, false) where none is installed. Whether a clip
//! can be played asks the entity's `Animator` directly, as `animation_play` does.

use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;
use ackee_render::animation::Animator;
use ackee_script_api::*;

use crate::api::HostState;
use crate::{CharacterApi, MatchState, ScriptHost, from_abi_entity};

/// Runs `f` with the character API the engine installed, or answers `default` without one.
fn with_characters<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn CharacterApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::character_api) {
        Some(api) => f(api, world),
        None => default,
    }
}

fn status(ok: bool) -> AckeeStatus {
    if ok { ACKEE_OK } else { ACKEE_ERROR }
}

pub(crate) fn animation_curve(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    out: OptOut<'_, f32>,
) -> bool {
    let entity = from_abi_entity(entity);
    let value = with_characters(state, world, None, |api, world| {
        api.animation_curve(world, entity, name)
    });
    match value {
        Some(value) => {
            out.set(value);
            true
        }
        None => false,
    }
}

pub(crate) fn animation_notify_active(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    notify: &str,
) -> bool {
    let entity = from_abi_entity(entity);
    with_characters(state, world, false, |api, world| {
        api.animation_notify_active(world, entity, notify)
    })
}

pub(crate) fn animation_link_layer(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    layer: &str,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    status(with_characters(state, world, false, |api, world| {
        api.link_animation_layer(world, entity, layer)
    }))
}

pub(crate) fn animation_unlink_layer(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    layer: &str,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    status(with_characters(state, world, false, |api, world| {
        api.unlink_animation_layer(world, entity, layer)
    }))
}

pub(crate) fn animation_warp_target(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    position: AckeeVec3,
    seconds: f32,
) -> AckeeStatus {
    let position = [position.x, position.y, position.z];
    if name.is_empty()
        || !position.iter().all(|v| v.is_finite())
        || !seconds.is_finite()
        || seconds <= 0.0
    {
        return ACKEE_ERROR;
    }
    let entity = from_abi_entity(entity);
    status(with_characters(state, world, false, |api, world| {
        api.set_warp_target(world, entity, name, position, seconds)
    }))
}

pub(crate) fn animation_clear_warp(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    status(with_characters(state, world, false, |api, world| {
        api.clear_warp(world, entity, name)
    }))
}

/// A choice as the ABI carries it, beside its clip's name.
pub(crate) fn match_state(choice: &MatchState) -> AckeeMatchState {
    AckeeMatchState {
        time: choice.time,
        cost: choice.cost,
        clip_length: u32::try_from(choice.clip.len()).unwrap_or(u32::MAX),
        searched: choice.searched,
        switched: choice.switched,
    }
}

pub(crate) fn animation_match_state(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeMatchState>,
    clip: TextOut<'_>,
) -> bool {
    let entity = from_abi_entity(entity);
    let Some(choice) = with_characters(state, world, None, |api, world| {
        api.motion_match_state(world, entity)
    }) else {
        return false;
    };
    clip.put(&choice.clip);
    out.set(match_state(&choice));
    true
}

pub(crate) fn animation_has_clip(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    clip: &str,
) -> bool {
    world
        .get::<Animator>(from_abi_entity(entity))
        .is_some_and(|animator| animator.clip_names().any(|name| name == clip))
}
