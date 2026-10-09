//! ABI 1.14 engine functions: animation graphs, rigs, sockets, blendshapes, faces, variants and
//! the wind a character's hair and clothes feel.
//!
//! Every one of these goes through the [`CharacterApi`] the engine installs on the host, because
//! the systems behind them live in `ackee_engine`, which depends on this crate to run scripts at
//! all. Where no implementation has been installed, each call answers exactly as it does for an
//! entity that has none of those components — a host that cannot reach the character systems
//! must not look different from a character that has not got them.
//!
//! None of these calls reads the renderer. They move the simulation, so a `--simulate` run does
//! the same thing a windowed one does, which is what parity between the two is made of.

use std::ffi::{c_char, c_void};

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::{abi_vec3, text};
use crate::{CharacterApi, CharacterParameter, ScriptHost, from_abi_entity};

/// Runs `f` with the character API the engine installed, or answers `default` without one.
fn with_characters<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn CharacterApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`), and
        // the character API is only read here, as the input source is in `api_gameplay`.
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::character_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

/// [`with_characters`] for a call whose answer is only a status.
fn status(host: *mut c_void, f: impl FnOnce(&dyn CharacterApi, &mut World) -> bool) -> AckeeStatus {
    with_characters(host, ACKEE_ERROR, |api, world| {
        if f(api, world) { ACKEE_OK } else { ACKEE_ERROR }
    })
}

/// Writes up to `capacity` bytes of `value` to `out` and returns its full length, as
/// `entity_name` and `terrain_layer_at` do. A null `out` only asks for the length.
///
/// # Safety
/// `out` must be null or writable for `capacity` bytes.
pub(crate) unsafe fn write_text(value: &str, out: *mut c_char, capacity: usize) -> usize {
    let bytes = value.as_bytes();
    if !out.is_null() {
        let count = bytes.len().min(capacity);
        // SAFETY: caller contract.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast::<u8>(), count) };
    }
    bytes.len()
}

// ----- Animation graphs ---------------------------------------------------------------------

/// The parameter a module passed, or `None` for a type a graph parameter cannot hold.
///
/// # Safety
/// `value`'s string member, if it is text, must be valid for its length.
unsafe fn from_abi_parameter(value: &AckeeValue) -> Option<CharacterParameter> {
    // SAFETY: `type_` selects the initialized member (module contract).
    unsafe {
        let d = &value.data;
        Some(match value.type_ {
            ACKEE_PROPERTY_BOOL => CharacterParameter::Bool(d.boolean),
            ACKEE_PROPERTY_I32 | ACKEE_PROPERTY_ENUM => CharacterParameter::Int(d.i32_),
            ACKEE_PROPERTY_F32 => CharacterParameter::Float(d.f32_),
            ACKEE_PROPERTY_VEC2 => CharacterParameter::Vec2([d.vec2.x, d.vec2.y]),
            ACKEE_PROPERTY_VEC3 => CharacterParameter::Vec3([d.vec3.x, d.vec3.y, d.vec3.z]),
            ACKEE_PROPERTY_STRING | ACKEE_PROPERTY_ASSET => {
                let text = if d.string.data.is_null() {
                    String::new()
                } else {
                    std::str::from_utf8(std::slice::from_raw_parts(
                        d.string.data.cast::<u8>(),
                        d.string.length,
                    ))
                    .ok()?
                    .to_owned()
                };
                CharacterParameter::Text(text)
            }
            _ => return None,
        })
    }
}

pub(crate) unsafe extern "C" fn animation_set_parameter(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    value: *const AckeeValue,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return ACKEE_ERROR;
    };
    // SAFETY: the module passes null or a readable value whose tag names its member.
    let Some(value) =
        (unsafe { value.as_ref() }).and_then(|value| unsafe { from_abi_parameter(value) })
    else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.set_parameter(world, from_abi_entity(entity), name, value)
    })
}

pub(crate) unsafe extern "C" fn animation_get_parameter(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    out: *mut AckeeValue,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return ACKEE_ERROR;
    };
    if out.is_null() {
        return ACKEE_ERROR;
    }
    // The text of a `Text` parameter has to outlive this call, so it is kept where the reflection
    // API keeps the text it hands out: alive until the script update finishes.
    let found = with_host(host, None, |state, world| {
        // SAFETY: as in `with_characters`.
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::character_api)?;
        let value = api.parameter(world, from_abi_entity(entity), name)?;
        Some(match value {
            CharacterParameter::Bool(v) => AckeeValue {
                type_: ACKEE_PROPERTY_BOOL,
                _reserved: 0,
                data: AckeeValueData { boolean: v },
            },
            CharacterParameter::Int(v) => AckeeValue {
                type_: ACKEE_PROPERTY_I32,
                _reserved: 0,
                data: AckeeValueData { i32_: v },
            },
            CharacterParameter::Float(v) => AckeeValue {
                type_: ACKEE_PROPERTY_F32,
                _reserved: 0,
                data: AckeeValueData { f32_: v },
            },
            CharacterParameter::Vec2([x, y]) => AckeeValue {
                type_: ACKEE_PROPERTY_VEC2,
                _reserved: 0,
                data: AckeeValueData {
                    vec2: AckeeVec2 { x, y },
                },
            },
            CharacterParameter::Vec3([x, y, z]) => AckeeValue {
                type_: ACKEE_PROPERTY_VEC3,
                _reserved: 0,
                data: AckeeValueData {
                    vec3: AckeeVec3 { x, y, z },
                },
            },
            CharacterParameter::Text(value) => {
                state.engine_text.push(value);
                let kept = state.engine_text.last().expect("just pushed");
                AckeeValue {
                    type_: ACKEE_PROPERTY_STRING,
                    _reserved: 0,
                    data: AckeeValueData {
                        string: AckeeStr {
                            data: kept.as_ptr().cast(),
                            length: kept.len(),
                        },
                    },
                }
            }
        })
    });
    match found {
        Some(value) => {
            // SAFETY: `out` is non-null and writable (module contract).
            unsafe { out.write(value) };
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) unsafe extern "C" fn animation_play_graph(
    host: *mut c_void,
    entity: AckeeEntity,
    path: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.play_graph(world, from_abi_entity(entity), path)
    })
}

pub(crate) unsafe extern "C" fn animation_state(
    host: *mut c_void,
    entity: AckeeEntity,
    machine: *const c_char,
    length: usize,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    // SAFETY: the module passes a valid string.
    let Some(machine) = (unsafe { text(machine, length) }) else {
        return 0;
    };
    let state = with_characters(host, None, |api, world| {
        api.current_state(world, from_abi_entity(entity), machine)
    });
    match state {
        // SAFETY: the module guarantees `out` is null or writable for `capacity` bytes.
        Some(state) => unsafe { write_text(&state, out, capacity) },
        None => 0,
    }
}

pub(crate) unsafe extern "C" fn animation_event_count(
    host: *mut c_void,
    entity: AckeeEntity,
) -> u32 {
    let count = with_characters(host, 0, |api, world| {
        api.animation_event_count(world, from_abi_entity(entity))
    });
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn animation_event(
    host: *mut c_void,
    entity: AckeeEntity,
    index: u32,
    clip_out: *mut c_char,
    clip_capacity: usize,
    name_out: *mut c_char,
    name_capacity: usize,
    out_clip_len: *mut usize,
    out_name_len: *mut usize,
) -> AckeeStatus {
    let found = with_characters(host, None, |api, world| {
        api.animation_event(world, from_abi_entity(entity), index as usize)
    });
    // Nothing is written for an index nobody fired, so a caller that ignores the status cannot
    // mistake a stale buffer for an event.
    let Some((clip, name)) = found else {
        return ACKEE_ERROR;
    };
    // SAFETY: the module guarantees each output is null or writable for its capacity, and each
    // length pointer is null or writable.
    unsafe {
        let clip_length = write_text(&clip, clip_out, clip_capacity);
        let name_length = write_text(&name, name_out, name_capacity);
        if !out_clip_len.is_null() {
            out_clip_len.write(clip_length);
        }
        if !out_name_len.is_null() {
            out_name_len.write(name_length);
        }
    }
    ACKEE_OK
}

// ----- Rigs ---------------------------------------------------------------------------------

pub(crate) unsafe extern "C" fn ik_set_target(
    host: *mut c_void,
    entity: AckeeEntity,
    chain: *const c_char,
    length: usize,
    position: *const AckeeVec3,
    rotation: *const AckeeQuat,
    weight: f32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(chain) = (unsafe { text(chain, length) }) else {
        return ACKEE_ERROR;
    };
    // SAFETY: the module passes null or a readable vector.
    let Some(position) = (unsafe { position.as_ref() }).map(|v| Vec3::new(v.x, v.y, v.z)) else {
        return ACKEE_ERROR;
    };
    // SAFETY: the module passes null (no rotation asked for) or a readable quaternion.
    let rotation = unsafe { rotation.as_ref() }.map(|q| Quat::from_xyzw(q.x, q.y, q.z, q.w));
    status(host, |api, world| {
        api.ik_set_target(
            world,
            from_abi_entity(entity),
            chain,
            position,
            rotation,
            weight,
        )
    })
}

pub(crate) unsafe extern "C" fn ik_clear_target(
    host: *mut c_void,
    entity: AckeeEntity,
    chain: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(chain) = (unsafe { text(chain, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.ik_clear_target(world, from_abi_entity(entity), chain)
    })
}

pub(crate) unsafe extern "C" fn ik_set_target_socket(
    host: *mut c_void,
    entity: AckeeEntity,
    chain: *const c_char,
    chain_length: usize,
    other: AckeeEntity,
    socket: *const c_char,
    socket_length: usize,
    weight: f32,
) -> AckeeStatus {
    // SAFETY: the module passes valid strings.
    let (Some(chain), Some(socket)) = (unsafe { text(chain, chain_length) }, unsafe {
        text(socket, socket_length)
    }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.ik_set_target_socket(
            world,
            from_abi_entity(entity),
            chain,
            from_abi_entity(other),
            socket,
            weight,
        )
    })
}

pub(crate) unsafe extern "C" fn look_at(
    host: *mut c_void,
    entity: AckeeEntity,
    chain: *const c_char,
    length: usize,
    target: *const AckeeVec3,
    weight: f32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(chain) = (unsafe { text(chain, length) }) else {
        return ACKEE_ERROR;
    };
    // SAFETY: the module passes null or a readable vector.
    let Some(target) = (unsafe { target.as_ref() }).map(|v| Vec3::new(v.x, v.y, v.z)) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.look_at(world, from_abi_entity(entity), chain, target, weight)
    })
}

pub(crate) unsafe extern "C" fn look_at_clear(
    host: *mut c_void,
    entity: AckeeEntity,
    chain: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(chain) = (unsafe { text(chain, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.clear_look_at(world, from_abi_entity(entity), chain)
    })
}

pub(crate) unsafe extern "C" fn foot_placement_set(
    host: *mut c_void,
    entity: AckeeEntity,
    enabled: bool,
) -> AckeeStatus {
    status(host, |api, world| {
        api.set_foot_placement(world, from_abi_entity(entity), enabled)
    })
}

pub(crate) unsafe extern "C" fn foot_features_set(
    host: *mut c_void,
    entity: AckeeEntity,
    foot: *const c_char,
    length: usize,
    features: u32,
    enabled: bool,
) -> AckeeStatus {
    // Zero length is every foot, and needs no string.
    let foot = if length == 0 {
        None
    } else {
        // SAFETY: the module passes a valid string.
        match unsafe { text(foot, length) } {
            Some(foot) => Some(foot),
            None => return ACKEE_ERROR,
        }
    };
    status(host, |api, world| {
        api.set_foot_features(world, from_abi_entity(entity), foot, features, enabled)
    })
}

pub(crate) unsafe extern "C" fn foot_state(
    host: *mut c_void,
    entity: AckeeEntity,
    foot: *const c_char,
    length: usize,
    out: *mut AckeeFootState,
) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    // SAFETY: the module passes a valid string.
    let Some(foot) = (unsafe { text(foot, length) }) else {
        return ACKEE_ERROR;
    };
    let found = with_characters(host, None, |api, world| {
        api.foot_state(world, from_abi_entity(entity), foot)
    });
    let Some(state) = found else {
        return ACKEE_ERROR;
    };
    // SAFETY: checked non-null above; the module guarantees it is writable.
    unsafe {
        out.write(AckeeFootState {
            pinned_at: abi_vec3(state.pinned_at),
            toe_roll: state.toe_roll,
            stride_ratio: state.stride_ratio,
            features: state.features,
            locked: state.locked,
        });
    }
    ACKEE_OK
}

// ----- Sockets, blendshapes, faces and variants ----------------------------------------------

pub(crate) unsafe extern "C" fn socket_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    out_position: *mut AckeeVec3,
    out_rotation: *mut AckeeQuat,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return ACKEE_ERROR;
    };
    let found = with_characters(host, None, |api, world| {
        api.socket_transform(world, from_abi_entity(entity), name)
    });
    let Some((position, rotation)) = found else {
        return ACKEE_ERROR;
    };
    if !out_position.is_null() {
        // SAFETY: the module guarantees a non-null output is writable.
        unsafe { out_position.write(abi_vec3(position)) };
    }
    if !out_rotation.is_null() {
        // SAFETY: as above.
        unsafe {
            out_rotation.write(AckeeQuat {
                x: rotation.x,
                y: rotation.y,
                z: rotation.z,
                w: rotation.w,
            })
        };
    }
    ACKEE_OK
}

pub(crate) unsafe extern "C" fn morph_set_weight(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    weight: f32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.set_morph_weight(world, from_abi_entity(entity), name, weight)
    })
}

pub(crate) unsafe extern "C" fn morph_get_weight(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
) -> f32 {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return 0.0;
    };
    with_characters(host, 0.0, |api, world| {
        api.morph_weight(world, from_abi_entity(entity), name)
    })
}

pub(crate) unsafe extern "C" fn face_set_weight(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    weight: f32,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.set_face_weight(world, from_abi_entity(entity), name, weight)
    })
}

pub(crate) unsafe extern "C" fn face_play_performance(
    host: *mut c_void,
    entity: AckeeEntity,
    path: *const c_char,
    length: usize,
    looping: bool,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.play_face_performance(world, from_abi_entity(entity), path, looping)
    })
}

pub(crate) unsafe extern "C" fn face_stop(host: *mut c_void, entity: AckeeEntity) -> AckeeStatus {
    status(host, |api, world| {
        api.stop_face(world, from_abi_entity(entity))
    })
}

pub(crate) unsafe extern "C" fn character_set_variant(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
) -> AckeeStatus {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return ACKEE_ERROR;
    };
    status(host, |api, world| {
        api.set_variant(world, from_abi_entity(entity), name)
    })
}

// ----- The weather ----------------------------------------------------------------------

pub(crate) unsafe extern "C" fn wind_set(host: *mut c_void, wind: *const AckeeVec3) -> AckeeStatus {
    if wind.is_null() {
        return ACKEE_ERROR;
    }
    // SAFETY: the module guarantees a non-null input is readable.
    let wind = unsafe { *wind };
    status(host, |api, world| {
        api.set_wind(world, [wind.x, wind.y, wind.z])
    })
}

pub(crate) unsafe extern "C" fn wind_get(host: *mut c_void, out: *mut AckeeVec3) -> AckeeStatus {
    if out.is_null() {
        return ACKEE_ERROR;
    }
    let wind = with_characters(host, [0.0; 3], |api, world| api.wind(world));
    // SAFETY: the module guarantees a non-null output is writable.
    unsafe { out.write(abi_vec3(Vec3::from(wind))) };
    ACKEE_OK
}
