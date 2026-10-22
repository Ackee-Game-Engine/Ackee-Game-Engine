//! ABI 1.33 engine functions (Phase 50): the sky; and ABI 1.49's image weight and night.
//!
//! Each call files an `ackee_scene::SkyRequest`, which the engine applies at the end of the
//! frame (`ackee_engine::sky`): the sky is the renderer's, which gameplay never touches.

use std::ffi::{c_char, c_void};

use ackee_scene::SkyRequest;

use crate::api::with_host;
use crate::api_gameplay::requests;

/// The path a module passed: `Some(None)` for none (null or empty), `None` for one that is not
/// UTF-8.
fn path(path: *const c_char, length: usize) -> Option<Option<String>> {
    if path.is_null() || length == 0 {
        return Some(None);
    }
    // SAFETY: the module passes a pointer valid for `length` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(path.cast::<u8>(), length) };
    std::str::from_utf8(bytes).ok().map(|s| Some(s.to_owned()))
}

fn file(host: *mut c_void, request: SkyRequest) -> bool {
    with_host(host, false, |_, world| {
        requests(world).sky.push(request);
        true
    })
}

pub(crate) unsafe extern "C" fn sky_set(
    host: *mut c_void,
    p: *const c_char,
    length: usize,
) -> bool {
    match path(p, length) {
        Some(path) => file(host, SkyRequest::Set(path)),
        None => false,
    }
}

pub(crate) unsafe extern "C" fn sky_blend(
    host: *mut c_void,
    p: *const c_char,
    length: usize,
    seconds: f32,
) -> bool {
    let seconds = if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    };
    match path(p, length) {
        Some(path) => file(host, SkyRequest::Blend(path, seconds)),
        None => false,
    }
}

pub(crate) unsafe extern "C" fn sky_rotation(host: *mut c_void, degrees: f32) {
    if degrees.is_finite() {
        file(host, SkyRequest::Rotation(degrees));
    }
}

pub(crate) unsafe extern "C" fn sky_exposure(host: *mut c_void, ev: f32) {
    if ev.is_finite() {
        file(host, SkyRequest::Exposure(ev.clamp(-16.0, 16.0)));
    }
}

pub(crate) unsafe extern "C" fn sky_image_weight(host: *mut c_void, weight: f32) {
    if weight.is_finite() {
        file(host, SkyRequest::ImageWeight(weight.clamp(0.0, 1.0)));
    }
}

pub(crate) unsafe extern "C" fn sky_night_set(host: *mut c_void, milky_way: f32, moon_phase: bool) {
    if milky_way.is_finite() {
        file(
            host,
            SkyRequest::Night {
                milky_way: milky_way.clamp(0.0, 4.0),
                moon_phase,
            },
        );
    }
}
