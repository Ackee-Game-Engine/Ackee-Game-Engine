//! ABI 1.44 (Phase 63): crowds drawn from vertex animation textures and the game's post
//! effects, answered by the engine through [`RenderExtrasApi`].

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;
use crate::{CrowdMember, RenderExtrasApi, ScriptHost, from_abi_entity};

fn with_extras<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn RenderExtrasApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`).
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::render_extras_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

fn from_abi(member: &AckeeVatMember) -> CrowdMember {
    CrowdMember {
        position: [member.position.x, member.position.y, member.position.z],
        yaw: member.yaw,
        scale: member.scale,
        clip: member.clip,
        time: member.time,
        speed: member.speed,
    }
}

pub(crate) unsafe extern "C" fn vat_member_count(host: *mut c_void, entity: AckeeEntity) -> u32 {
    with_extras(host, 0, |api, world| {
        api.member_count(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn vat_member(
    host: *mut c_void,
    entity: AckeeEntity,
    member: u32,
    out: *mut AckeeVatMember,
) -> bool {
    let found = with_extras(host, None, |api, world| {
        api.member(world, from_abi_entity(entity), member)
    });
    match found {
        Some(m) => {
            if !out.is_null() {
                // SAFETY: the module passes a writable member.
                unsafe {
                    out.write(AckeeVatMember {
                        position: AckeeVec3 {
                            x: m.position[0],
                            y: m.position[1],
                            z: m.position[2],
                        },
                        yaw: m.yaw,
                        scale: m.scale,
                        clip: m.clip,
                        time: m.time,
                        speed: m.speed,
                    });
                }
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn vat_set_member(
    host: *mut c_void,
    entity: AckeeEntity,
    member: u32,
    value: *const AckeeVatMember,
) -> bool {
    if value.is_null() {
        return false;
    }
    // SAFETY: the module passes a readable member.
    let value = from_abi(unsafe { &*value });
    with_extras(host, false, |api, world| {
        api.set_member(world, from_abi_entity(entity), member, value)
    })
}

pub(crate) unsafe extern "C" fn vat_add_member(
    host: *mut c_void,
    entity: AckeeEntity,
    value: *const AckeeVatMember,
) -> u32 {
    if value.is_null() {
        return ACKEE_NO_MEMBER;
    }
    // SAFETY: the module passes a readable member.
    let value = from_abi(unsafe { &*value });
    with_extras(host, None, |api, world| {
        api.add_member(world, from_abi_entity(entity), value)
    })
    .unwrap_or(ACKEE_NO_MEMBER)
}

pub(crate) unsafe extern "C" fn vat_play(
    host: *mut c_void,
    entity: AckeeEntity,
    member: u32,
    clip: *const c_char,
    clip_length: usize,
    time: f32,
    speed: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(clip) = (unsafe { text(clip, clip_length) }) else {
        return false;
    };
    with_extras(host, false, |api, world| {
        api.play(world, from_abi_entity(entity), member, clip, time, speed)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn post_effect_set(
    host: *mut c_void,
    effect: *const c_char,
    effect_length: usize,
    parameter: *const c_char,
    parameter_length: usize,
    x: f32,
    y: f32,
    z: f32,
    w: f32,
) -> bool {
    // SAFETY: the module passes valid strings.
    let (Some(effect), Some(parameter)) = (unsafe { text(effect, effect_length) }, unsafe {
        text(parameter, parameter_length)
    }) else {
        return false;
    };
    with_extras(host, false, |api, world| {
        api.post_set(world, effect, parameter, [x, y, z, w])
    })
}

pub(crate) unsafe extern "C" fn post_effect_get(
    host: *mut c_void,
    effect: *const c_char,
    effect_length: usize,
    parameter: *const c_char,
    parameter_length: usize,
    out: *mut f32,
) -> bool {
    // SAFETY: the module passes valid strings.
    let (Some(effect), Some(parameter)) = (unsafe { text(effect, effect_length) }, unsafe {
        text(parameter, parameter_length)
    }) else {
        return false;
    };
    let value = with_extras(host, None, |api, world| {
        api.post_get(world, effect, parameter)
    });
    match value {
        Some(value) => {
            if !out.is_null() {
                // SAFETY: the module passes four writable floats.
                unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out, 4) };
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn post_effect_enable(
    host: *mut c_void,
    effect: *const c_char,
    effect_length: usize,
    enabled: bool,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(effect) = (unsafe { text(effect, effect_length) }) else {
        return false;
    };
    with_extras(host, false, |api, world| {
        api.post_enable(world, effect, enabled)
    })
}

// ----- ABI 1.49 (Phases 41, 51g and 67c) ---------------------------------------------------------

pub(crate) unsafe extern "C" fn crowd_bands_set(
    host: *mut c_void,
    entity: AckeeEntity,
    bands: *const AckeeCrowdBands,
) -> bool {
    // SAFETY: the module passes null or a readable `AckeeCrowdBands`.
    let Some(bands) = (unsafe { bands.as_ref() }) else {
        return false;
    };
    let values = [bands.near_distance, bands.mid_distance, bands.cull_distance];
    let ordered = values.iter().all(|v| v.is_finite() && *v >= 0.0)
        && bands.mid_distance >= bands.near_distance;
    if !ordered {
        return false;
    }
    with_extras(host, false, |api, world| {
        api.set_crowd_bands(world, from_abi_entity(entity), values)
    })
}

pub(crate) unsafe extern "C" fn crowd_bands_get(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeCrowdBands,
) -> bool {
    let Some([near_distance, mid_distance, cull_distance]) =
        with_extras(host, None, |api, world| {
            api.crowd_bands(world, from_abi_entity(entity))
        })
    else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable `AckeeCrowdBands`.
        unsafe {
            out.write(AckeeCrowdBands {
                near_distance,
                mid_distance,
                cull_distance,
            });
        }
    }
    true
}

pub(crate) unsafe extern "C" fn impostor_set(
    host: *mut c_void,
    entity: AckeeEntity,
    impostor: *const AckeeImpostor,
) -> bool {
    // SAFETY: the module passes null or a readable `AckeeImpostor`.
    let Some(raw) = (unsafe { impostor.as_ref() }) else {
        return false;
    };
    let usable = raw.distance.is_finite()
        && raw.distance >= 0.0
        && raw.fade.is_finite()
        && raw.fade >= 0.0
        && raw.frames > 0
        && raw.resolution > 0;
    if !usable {
        return false;
    }
    let desc = ackee_scene::render_extras::ImpostorDesc {
        distance: raw.distance,
        fade: raw.fade,
        frames: raw.frames,
        resolution: raw.resolution,
        hemisphere: raw.hemisphere != 0,
        shadows: raw.shadows != 0,
    };
    with_extras(host, false, |api, world| {
        api.set_impostor(world, from_abi_entity(entity), desc)
    })
}

pub(crate) unsafe extern "C" fn impostor_clear(host: *mut c_void, entity: AckeeEntity) -> bool {
    with_extras(host, false, |api, world| {
        api.clear_impostor(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn particle_count(host: *mut c_void, entity: AckeeEntity) -> u32 {
    with_extras(host, None, |api, world| {
        api.particles(world, from_abi_entity(entity))
    })
    .map_or(0, |(count, _)| count)
}

pub(crate) unsafe extern "C" fn particle_state_hash(host: *mut c_void, entity: AckeeEntity) -> u64 {
    with_extras(host, None, |api, world| {
        api.particles(world, from_abi_entity(entity))
    })
    .map_or(0, |(_, hash)| hash)
}
