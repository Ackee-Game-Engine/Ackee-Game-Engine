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

use crate::api::HostState;
use ackee_abi_core::{OptOut, Out, TextOut, Value};

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api_gameplay::abi_vec3;
use crate::{CharacterApi, CharacterParameter, ScriptHost, from_abi_entity};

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

/// [`with_characters`] for a call whose answer is only a status.
fn status(
    state: &mut HostState,
    world: &mut World,
    f: impl FnOnce(&dyn CharacterApi, &mut World) -> bool,
) -> AckeeStatus {
    with_characters(state, world, ACKEE_ERROR, |api, world| {
        if f(api, world) { ACKEE_OK } else { ACKEE_ERROR }
    })
}

// ----- Animation graphs ---------------------------------------------------------------------

/// The parameter a module passed, or `None` for a type a graph parameter cannot hold.
fn parameter_of(value: Value<'_>) -> Option<CharacterParameter> {
    Some(match value {
        Value::Bool(v) => CharacterParameter::Bool(v),
        Value::I32(v) | Value::Enum(v) => CharacterParameter::Int(v),
        Value::F32(v) => CharacterParameter::Float(v),
        Value::Vec2(v) => CharacterParameter::Vec2(v),
        Value::Vec3(v) => CharacterParameter::Vec3(v),
        Value::String(text) | Value::Asset(text) => CharacterParameter::Text(text.to_owned()),
        _ => return None,
    })
}

pub(crate) fn animation_set_parameter(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    value: Value<'_>,
) -> AckeeStatus {
    let Some(value) = parameter_of(value) else {
        return ACKEE_ERROR;
    };
    status(state, world, |api, world| {
        api.set_parameter(world, from_abi_entity(entity), name, value)
    })
}

pub(crate) fn animation_get_parameter(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    out: Out<'_, AckeeValue>,
) -> AckeeStatus {
    // The text of a `Text` parameter has to outlive this call, so it is kept where the reflection
    // API keeps the text it hands out: alive until the script update finishes.
    let found = (|| {
        let api = state.script_host().and_then(ScriptHost::character_api)?;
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
    })();
    match found {
        Some(value) => {
            out.write(value);
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn animation_play_graph(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.play_graph(world, from_abi_entity(entity), path)
    })
}

pub(crate) fn animation_state(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    machine: &str,
    out: TextOut<'_>,
) -> usize {
    let state = with_characters(state, world, None, |api, world| {
        api.current_state(world, from_abi_entity(entity), machine)
    });
    match state {
        Some(state) => out.put(&state),
        None => 0,
    }
}

pub(crate) fn animation_event_count(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u32 {
    let count = with_characters(state, world, 0, |api, world| {
        api.animation_event_count(world, from_abi_entity(entity))
    });
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn animation_event(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    index: u32,
    clip_out: TextOut<'_>,
    name_out: TextOut<'_>,
    out_clip_len: OptOut<'_, usize>,
    out_name_len: OptOut<'_, usize>,
) -> AckeeStatus {
    let found = with_characters(state, world, None, |api, world| {
        api.animation_event(world, from_abi_entity(entity), index as usize)
    });
    // Nothing is written for an index nobody fired, so a caller that ignores the status cannot
    // mistake a stale buffer for an event.
    let Some((clip, name)) = found else {
        return ACKEE_ERROR;
    };
    out_clip_len.set(clip_out.put(&clip));
    out_name_len.set(name_out.put(&name));
    ACKEE_OK
}

// ----- Rigs ---------------------------------------------------------------------------------

pub(crate) fn ik_set_target(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    chain: &str,
    position: AckeeVec3,
    rotation: Option<AckeeQuat>,
    weight: f32,
) -> AckeeStatus {
    let position = Vec3::new(position.x, position.y, position.z);
    // Null is no rotation asked for.
    let rotation = rotation.map(|q| Quat::from_xyzw(q.x, q.y, q.z, q.w));
    status(state, world, |api, world| {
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

pub(crate) fn ik_clear_target(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    chain: &str,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.ik_clear_target(world, from_abi_entity(entity), chain)
    })
}

pub(crate) fn ik_set_target_socket(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    chain: &str,
    other: AckeeEntity,
    socket: &str,
    weight: f32,
) -> AckeeStatus {
    status(state, world, |api, world| {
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

pub(crate) fn look_at(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    chain: &str,
    target: AckeeVec3,
    weight: f32,
) -> AckeeStatus {
    let target = Vec3::new(target.x, target.y, target.z);
    status(state, world, |api, world| {
        api.look_at(world, from_abi_entity(entity), chain, target, weight)
    })
}

pub(crate) fn look_at_clear(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    chain: &str,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.clear_look_at(world, from_abi_entity(entity), chain)
    })
}

pub(crate) fn foot_placement_set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    enabled: bool,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.set_foot_placement(world, from_abi_entity(entity), enabled)
    })
}

pub(crate) fn foot_features_set(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    foot: &[u8],
    features: u32,
    enabled: bool,
) -> AckeeStatus {
    // Zero length is every foot, and needs no string.
    let foot = if foot.is_empty() {
        None
    } else {
        match std::str::from_utf8(foot) {
            Ok(foot) => Some(foot),
            Err(_) => return ACKEE_ERROR,
        }
    };
    status(state, world, |api, world| {
        api.set_foot_features(world, from_abi_entity(entity), foot, features, enabled)
    })
}

pub(crate) fn foot_state(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    foot: &str,
    out: Out<'_, AckeeFootState>,
) -> AckeeStatus {
    let found = with_characters(state, world, None, |api, world| {
        api.foot_state(world, from_abi_entity(entity), foot)
    });
    let Some(state) = found else {
        return ACKEE_ERROR;
    };
    out.write(AckeeFootState {
        pinned_at: abi_vec3(state.pinned_at),
        toe_roll: state.toe_roll,
        stride_ratio: state.stride_ratio,
        features: state.features,
        locked: state.locked,
    });
    ACKEE_OK
}

// ----- Sockets, blendshapes, faces and variants ----------------------------------------------

pub(crate) fn socket_transform(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    out_position: OptOut<'_, AckeeVec3>,
    out_rotation: OptOut<'_, AckeeQuat>,
) -> AckeeStatus {
    let found = with_characters(state, world, None, |api, world| {
        api.socket_transform(world, from_abi_entity(entity), name)
    });
    let Some((position, rotation)) = found else {
        return ACKEE_ERROR;
    };
    out_position.set(abi_vec3(position));
    out_rotation.set(AckeeQuat {
        x: rotation.x,
        y: rotation.y,
        z: rotation.z,
        w: rotation.w,
    });
    ACKEE_OK
}

pub(crate) fn morph_set_weight(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    weight: f32,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.set_morph_weight(world, from_abi_entity(entity), name, weight)
    })
}

pub(crate) fn morph_get_weight(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
) -> f32 {
    with_characters(state, world, 0.0, |api, world| {
        api.morph_weight(world, from_abi_entity(entity), name)
    })
}

pub(crate) fn face_set_weight(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    weight: f32,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.set_face_weight(world, from_abi_entity(entity), name, weight)
    })
}

pub(crate) fn face_play_performance(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
    looping: bool,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.play_face_performance(world, from_abi_entity(entity), path, looping)
    })
}

pub(crate) fn face_stop(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.stop_face(world, from_abi_entity(entity))
    })
}

pub(crate) fn character_set_variant(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
) -> AckeeStatus {
    status(state, world, |api, world| {
        api.set_variant(world, from_abi_entity(entity), name)
    })
}

// ----- The weather ----------------------------------------------------------------------

pub(crate) fn wind_set(state: &mut HostState, world: &mut World, wind: AckeeVec3) -> AckeeStatus {
    status(state, world, |api, world| {
        api.set_wind(world, [wind.x, wind.y, wind.z])
    })
}

pub(crate) fn wind_get(
    state: &mut HostState,
    world: &mut World,
    out: Out<'_, AckeeVec3>,
) -> AckeeStatus {
    let wind = with_characters(state, world, [0.0; 3], |api, world| api.wind(world));
    out.write(abi_vec3(Vec3::from(wind)));
    ACKEE_OK
}
