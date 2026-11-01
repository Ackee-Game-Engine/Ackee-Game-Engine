//! ABI 1.33 engine functions (Phase 50): the sky; and ABI 1.49's image weight and night.
//!
//! Each call files an `ackee_scene::SkyRequest`, which the engine applies at the end of the
//! frame (`ackee_engine::sky`): the sky is the renderer's, which gameplay never touches.

use crate::api::HostState;
use ackee_ecs::World;

use ackee_scene::SkyRequest;

use crate::api_gameplay::requests;

/// The path a module passed: `Some(None)` for none (null or empty), `None` for one that is not
/// UTF-8.
fn path(path: Option<&[u8]>) -> Option<Option<String>> {
    match path {
        None | Some([]) => Some(None),
        Some(bytes) => std::str::from_utf8(bytes).ok().map(|s| Some(s.to_owned())),
    }
}

fn file(world: &mut World, request: SkyRequest) -> bool {
    requests(world).sky.push(request);
    true
}

pub(crate) fn sky_set(_: &mut HostState, world: &mut World, p: Option<&[u8]>) -> bool {
    match path(p) {
        Some(path) => file(world, SkyRequest::Set(path)),
        None => false,
    }
}

pub(crate) fn sky_blend(
    _: &mut HostState,
    world: &mut World,
    p: Option<&[u8]>,
    seconds: f32,
) -> bool {
    let seconds = if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    };
    match path(p) {
        Some(path) => file(world, SkyRequest::Blend(path, seconds)),
        None => false,
    }
}

pub(crate) fn sky_rotation(_: &mut HostState, world: &mut World, degrees: f32) {
    if degrees.is_finite() {
        file(world, SkyRequest::Rotation(degrees));
    }
}

pub(crate) fn sky_exposure(_: &mut HostState, world: &mut World, ev: f32) {
    if ev.is_finite() {
        file(world, SkyRequest::Exposure(ev.clamp(-16.0, 16.0)));
    }
}

pub(crate) fn sky_image_weight(_: &mut HostState, world: &mut World, weight: f32) {
    if weight.is_finite() {
        file(world, SkyRequest::ImageWeight(weight.clamp(0.0, 1.0)));
    }
}

pub(crate) fn sky_night_set(
    _: &mut HostState,
    world: &mut World,
    milky_way: f32,
    moon_phase: bool,
) {
    if milky_way.is_finite() {
        file(
            world,
            SkyRequest::Night {
                milky_way: milky_way.clamp(0.0, 4.0),
                moon_phase,
            },
        );
    }
}
