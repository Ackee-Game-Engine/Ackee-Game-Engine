//! Engine functions that act for the component calling them: input, the entity's transform
//! and character controller, animation, overlaps, despawns, UI and saves. Graphs reach them
//! as `native.*` nodes; each goes through the same module API function C++ and Rust code
//! calls, so a graph gets exactly what the SDKs get (networked input, deferred despawns,
//! world-space transforms).
//!
//! An entity argument of 0 (a pin's default) means the calling component's entity.

use std::ffi::{c_char, c_void};

use ackee_ecs::Entity;
use ackee_reflect::{FunctionFlags, PropertyValue, TypeDesc};
use ackee_script_api::{
    ACKEE_OK, ACKEE_PROPERTY_BOOL, ACKEE_PROPERTY_F32, ACKEE_PROPERTY_I32, ACKEE_PROPERTY_STRING,
    ACKEE_PROPERTY_VEC2, ACKEE_PROPERTY_VEC3, AckeeCharacterMove, AckeeColor, AckeeEntity,
    AckeeQuat, AckeeRect, AckeeStatus, AckeeStr, AckeeTransform, AckeeValue, AckeeValueData,
    AckeeVec2, AckeeVec3, AckeeWeather,
};

use crate::api::HOST_API;
use crate::natives::{Native, NativeCall, describe};
use crate::{WeatherField, from_abi_entity, to_abi_entity};

/// # Safety
/// `host` must be the host pointer of a running callback; `entity` is its component's entity.
pub(crate) type ContextFn = unsafe fn(
    host: *mut c_void,
    entity: Entity,
    args: &[PropertyValue],
) -> Result<Option<PropertyValue>, String>;

pub(crate) fn context(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
    call: ContextFn,
) -> Native {
    Native {
        desc: describe(name, flags, params, returns),
        call: NativeCall::Context(call),
        category: "",
        covers: &[],
        latent: false,
        hidden: false,
    }
}

pub(crate) fn text(value: &PropertyValue) -> &str {
    match value {
        PropertyValue::String(s) | PropertyValue::Asset(s) => s,
        _ => "",
    }
}

pub(crate) fn float(value: &PropertyValue) -> f32 {
    match value {
        PropertyValue::F32(v) => *v,
        _ => 0.0,
    }
}

pub(crate) fn vec(value: &PropertyValue) -> [f32; 4] {
    match value {
        PropertyValue::Vec2([x, y]) => [*x, *y, 0.0, 0.0],
        PropertyValue::Vec3([x, y, z]) => [*x, *y, *z, 0.0],
        PropertyValue::Vec4(v) | PropertyValue::Quat(v) | PropertyValue::Color(v) => *v,
        _ => [0.0; 4],
    }
}

/// A vector argument's first three parts.
fn point3(value: &PropertyValue) -> crate::debug_shapes::V3 {
    let [x, y, z, _] = vec(value);
    [x, y, z]
}

/// Draws `lines` this frame through `debug_line`, in `color`, over the scene with `on_top`.
///
/// # Safety
/// `host` must be a live callback context's host pointer.
unsafe fn draw_lines(
    host: *mut c_void,
    lines: &[(crate::debug_shapes::V3, crate::debug_shapes::V3)],
    color: &PropertyValue,
    on_top: &PropertyValue,
) {
    let [r, g, b, a] = vec(color);
    let color = AckeeColor { r, g, b, a };
    let on_top = matches!(on_top, PropertyValue::Bool(true));
    for &(from, to) in lines {
        let from = AckeeVec3 {
            x: from[0],
            y: from[1],
            z: from[2],
        };
        let to = AckeeVec3 {
            x: to[0],
            y: to[1],
            z: to[2],
        };
        // SAFETY: caller contract; the three values are readable.
        unsafe { (HOST_API.debug_line)(host, &from, &to, &color, on_top) };
    }
}

/// The entity an argument names: 0 is the caller's.
pub(crate) fn target(entity: Entity, value: &PropertyValue) -> AckeeEntity {
    match value {
        PropertyValue::Entity(bits) if *bits != 0 => to_abi_entity(Entity::from_bits(*bits)),
        _ => to_abi_entity(entity),
    }
}

/// The entity's world transform.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn transform(host: *mut c_void, entity: AckeeEntity) -> Result<AckeeTransform, String> {
    let zero = AckeeVec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    let mut out = AckeeTransform {
        translation: zero,
        rotation: AckeeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        },
        scale: zero,
    };
    // SAFETY: `host` is live (caller contract) and `out` is writable.
    if unsafe { (HOST_API.get_transform)(host, entity, &mut out) } == ACKEE_OK {
        Ok(out)
    } else {
        Err("the entity has no transform".into())
    }
}

/// Reads the entity's world transform, changes it and writes it back, as the SDKs'
/// `transform_mut` does.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn modify_transform(
    host: *mut c_void,
    entity: AckeeEntity,
    change: impl FnOnce(&mut AckeeTransform),
) -> Result<Option<PropertyValue>, String> {
    // SAFETY: caller contract.
    let mut value = unsafe { transform(host, entity) }?;
    change(&mut value);
    // SAFETY: `host` is live and `value` readable.
    if unsafe { (HOST_API.set_transform)(host, entity, &value) } == ACKEE_OK {
        Ok(None)
    } else {
        Err("the transform can't be set".into())
    }
}

/// Calls an API function taking a string and returning a plain value.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn with_name<T>(
    host: *mut c_void,
    name: &str,
    f: unsafe extern "C" fn(*mut c_void, *const std::ffi::c_char, usize) -> T,
) -> T {
    // SAFETY: the name is valid for the call and `host` is live.
    unsafe { f(host, name.as_ptr().cast(), name.len()) }
}

// ----- Characters (ABI 1.14) ----------------------------------------------------------------

/// Calls an API function taking an entity, a name and nothing else.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn named(
    host: *mut c_void,
    entity: AckeeEntity,
    name: &str,
    what: &str,
    f: unsafe extern "C" fn(*mut c_void, AckeeEntity, *const c_char, usize) -> AckeeStatus,
) -> Result<Option<PropertyValue>, String> {
    // SAFETY: the name is valid for the call and `host` is live.
    if unsafe { f(host, entity, name.as_ptr().cast(), name.len()) } == ACKEE_OK {
        Ok(None)
    } else {
        Err(format!("the entity has no {what} `{name}`"))
    }
}

/// The ABI value a graph pin holds. Text borrows from `value`, which outlives the call.
fn to_parameter(value: &PropertyValue) -> Option<AckeeValue> {
    let (type_, data) = match value {
        PropertyValue::Bool(v) => (ACKEE_PROPERTY_BOOL, AckeeValueData { boolean: *v }),
        PropertyValue::I32(v) | PropertyValue::Enum(v) => {
            (ACKEE_PROPERTY_I32, AckeeValueData { i32_: *v })
        }
        PropertyValue::F32(v) => (ACKEE_PROPERTY_F32, AckeeValueData { f32_: *v }),
        PropertyValue::Vec2([x, y]) => (
            ACKEE_PROPERTY_VEC2,
            AckeeValueData {
                vec2: AckeeVec2 { x: *x, y: *y },
            },
        ),
        PropertyValue::Vec3([x, y, z]) => (
            ACKEE_PROPERTY_VEC3,
            AckeeValueData {
                vec3: AckeeVec3 {
                    x: *x,
                    y: *y,
                    z: *z,
                },
            },
        ),
        PropertyValue::String(s) | PropertyValue::Asset(s) => (
            ACKEE_PROPERTY_STRING,
            AckeeValueData {
                string: AckeeStr {
                    data: s.as_ptr().cast(),
                    length: s.len(),
                },
            },
        ),
        _ => return None,
    };
    Some(AckeeValue {
        type_,
        _reserved: 0,
        data,
    })
}

/// A `Set Animation Parameter` node for one pin type. The five of them share this body: the
/// value crosses the ABI as an [`AckeeValue`] whatever its type, so only the pin differs.
fn set_parameter_node(suffix: &str, ty: TypeDesc) -> Native {
    context(
        &format!("set_animation_parameter_{suffix}"),
        FunctionFlags::default(),
        &[
            ("entity", TypeDesc::Entity),
            ("name", TypeDesc::String),
            ("value", ty),
        ],
        None,
        |host, me, args| {
            let name = text(&args[1]);
            let Some(value) = to_parameter(&args[2]) else {
                return Err("that value cannot be a graph parameter".into());
            };
            // SAFETY: the name and the value are valid for the call.
            let status = unsafe {
                (HOST_API.animation_set_parameter)(
                    host,
                    target(me, &args[0]),
                    name.as_ptr().cast(),
                    name.len(),
                    &value,
                )
            };
            if status == ACKEE_OK {
                Ok(None)
            } else {
                Err(format!("the animation graph has no parameter `{name}`"))
            }
        },
    )
}

/// A `Get Animation Parameter` node for one pin type. A parameter the graph holds as another
/// type reads as that type's zero, because a node's pin has one type and a graph that asks for
/// the wrong one has a mistake in it rather than a value.
fn parameter_node(suffix: &str, ty: TypeDesc) -> Native {
    // A node's function is a plain pointer and cannot capture the pin's type, so there is one
    // per type; each of them reads the parameter and asks `parameter_as` for its own.
    let call: ContextFn = match ty {
        TypeDesc::Bool => |host, me, args| {
            let value = read_parameter(host, target(me, &args[0]), text(&args[1]))?;
            Ok(Some(parameter_as(&value, &TypeDesc::Bool)))
        },
        TypeDesc::I32 => |host, me, args| {
            let value = read_parameter(host, target(me, &args[0]), text(&args[1]))?;
            Ok(Some(parameter_as(&value, &TypeDesc::I32)))
        },
        TypeDesc::Vec3 => |host, me, args| {
            let value = read_parameter(host, target(me, &args[0]), text(&args[1]))?;
            Ok(Some(parameter_as(&value, &TypeDesc::Vec3)))
        },
        TypeDesc::Vec2 => |host, me, args| {
            let value = read_parameter(host, target(me, &args[0]), text(&args[1]))?;
            Ok(Some(parameter_as(&value, &TypeDesc::Vec2)))
        },
        TypeDesc::String => |host, me, args| {
            let value = read_parameter(host, target(me, &args[0]), text(&args[1]))?;
            Ok(Some(parameter_as(&value, &TypeDesc::String)))
        },
        _ => |host, me, args| {
            let value = read_parameter(host, target(me, &args[0]), text(&args[1]))?;
            Ok(Some(parameter_as(&value, &TypeDesc::F32)))
        },
    };
    context(
        &format!("animation_parameter_{suffix}"),
        FunctionFlags::PURE,
        &[("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
        Some(ty),
        call,
    )
}

/// One graph parameter as a pin of `want` holds it: the value where the two types agree, and
/// `want`'s zero where they do not.
fn parameter_as(value: &AckeeValue, want: &TypeDesc) -> PropertyValue {
    // SAFETY: `type_` names the initialized member of the union (the host's own contract), and a
    // string points at engine text that lives until this script update finishes.
    unsafe {
        let d = &value.data;
        match want {
            TypeDesc::Bool => PropertyValue::Bool(value.type_ == ACKEE_PROPERTY_BOOL && d.boolean),
            TypeDesc::I32 => PropertyValue::I32(match value.type_ {
                ACKEE_PROPERTY_I32 => d.i32_,
                _ => 0,
            }),
            TypeDesc::Vec3 => PropertyValue::Vec3(match value.type_ {
                ACKEE_PROPERTY_VEC3 => [d.vec3.x, d.vec3.y, d.vec3.z],
                _ => [0.0; 3],
            }),
            TypeDesc::Vec2 => PropertyValue::Vec2(match value.type_ {
                ACKEE_PROPERTY_VEC2 => [d.vec2.x, d.vec2.y],
                _ => [0.0; 2],
            }),
            TypeDesc::String => PropertyValue::String(match value.type_ {
                ACKEE_PROPERTY_STRING if !d.string.data.is_null() => String::from_utf8_lossy(
                    std::slice::from_raw_parts(d.string.data.cast::<u8>(), d.string.length),
                )
                .into_owned(),
                _ => String::new(),
            }),
            _ => PropertyValue::F32(match value.type_ {
                ACKEE_PROPERTY_F32 => d.f32_,
                _ => 0.0,
            }),
        }
    }
}

/// Reads one graph parameter, or says which one is missing. `host` must be a live callback's.
fn read_parameter(
    host: *mut c_void,
    entity: AckeeEntity,
    name: &str,
) -> Result<AckeeValue, String> {
    let mut out = AckeeValue {
        type_: 0,
        _reserved: 0,
        data: AckeeValueData { i64_: 0 },
    };
    // SAFETY: the name is valid for the call and `out` is writable.
    let status = unsafe {
        (HOST_API.animation_get_parameter)(host, entity, name.as_ptr().cast(), name.len(), &mut out)
    };
    if status == ACKEE_OK {
        Ok(out)
    } else {
        Err(format!("the animation graph has no parameter `{name}`"))
    }
}

/// One clip event the entity's graph fired, as (clip, name), or `None` for an index nobody fired.
///
/// Asked for twice, as every string-returning call in this table is: once with no buffers for the
/// lengths and once to fill them. A graph pin holds an index as an `i32`, so a negative one is a
/// mistake in the graph rather than an event and answers like an index past the end.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn animation_event(
    host: *mut c_void,
    entity: AckeeEntity,
    index: &PropertyValue,
) -> Option<(String, String)> {
    let index = match index {
        PropertyValue::I32(value) => u32::try_from(*value).ok()?,
        _ => return None,
    };
    let (mut clip_length, mut name_length) = (0usize, 0usize);
    // SAFETY: caller contract; null buffers ask only for the lengths.
    let status = unsafe {
        (HOST_API.animation_event)(
            host,
            entity,
            index,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            0,
            &mut clip_length,
            &mut name_length,
        )
    };
    if status != ACKEE_OK {
        return None;
    }
    let mut clip = vec![0u8; clip_length];
    let mut name = vec![0u8; name_length];
    // SAFETY: both buffers are writable for the lengths the call just reported.
    let status = unsafe {
        (HOST_API.animation_event)(
            host,
            entity,
            index,
            clip.as_mut_ptr().cast(),
            clip.len(),
            name.as_mut_ptr().cast(),
            name.len(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if status != ACKEE_OK {
        return None;
    }
    Some((
        String::from_utf8_lossy(&clip).into_owned(),
        String::from_utf8_lossy(&name).into_owned(),
    ))
}

/// Whether the entity's animation graph fired a clip event called `wanted` this tick.
///
/// # Safety
/// As for [`ContextFn`].
pub(crate) unsafe fn fired(host: *mut c_void, who: AckeeEntity, wanted: &str) -> bool {
    // SAFETY: caller contract.
    let count = unsafe { (HOST_API.animation_event_count)(host, who) };
    (0..count).any(|index| {
        // SAFETY: as above; the index is one the count offered.
        unsafe { animation_event(host, who, &PropertyValue::I32(index as i32)) }
            .is_some_and(|(_, name)| name == wanted)
    })
}

/// The character nodes, in a stable order.
fn character_natives() -> Vec<Native> {
    let pure = FunctionFlags::PURE;
    let impure = FunctionFlags::default();
    let entity = || ("entity", TypeDesc::Entity);
    let mut natives = vec![
        set_parameter_node("f32", TypeDesc::F32)
            .at("Animation|Parameters", &["animation_set_parameter"]),
        set_parameter_node("bool", TypeDesc::Bool)
            .at("Animation|Parameters", &["animation_set_parameter"]),
        set_parameter_node("i32", TypeDesc::I32)
            .at("Animation|Parameters", &["animation_set_parameter"]),
        set_parameter_node("vec3", TypeDesc::Vec3)
            .at("Animation|Parameters", &["animation_set_parameter"]),
        set_parameter_node("text", TypeDesc::String)
            .at("Animation|Parameters", &["animation_set_parameter"]),
        set_parameter_node("vec2", TypeDesc::Vec2)
            .at("Animation|Parameters", &["animation_set_parameter"]),
        parameter_node("f32", TypeDesc::F32)
            .at("Animation|Parameters", &["animation_get_parameter"]),
        parameter_node("bool", TypeDesc::Bool)
            .at("Animation|Parameters", &["animation_get_parameter"]),
        parameter_node("i32", TypeDesc::I32)
            .at("Animation|Parameters", &["animation_get_parameter"]),
        parameter_node("vec3", TypeDesc::Vec3)
            .at("Animation|Parameters", &["animation_get_parameter"]),
        parameter_node("text", TypeDesc::String)
            .at("Animation|Parameters", &["animation_get_parameter"]),
        parameter_node("vec2", TypeDesc::Vec2)
            .at("Animation|Parameters", &["animation_get_parameter"]),
    ];
    natives.extend([
        context(
            "play_animation_graph",
            impure,
            &[entity(), ("path", TypeDesc::Asset)],
            None,
            |host, me, args| {
                let path = text(&args[1]);
                // SAFETY: the path is valid for the call.
                let status = unsafe {
                    (HOST_API.animation_play_graph)(
                        host,
                        target(me, &args[0]),
                        path.as_ptr().cast(),
                        path.len(),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity cannot play `{path}`"))
                }
            },
        )
        .at("Animation|Graphs", &["animation_play_graph"]),
        context(
            "animation_state",
            pure,
            &[entity(), ("machine", TypeDesc::String)],
            Some(TypeDesc::String),
            |host, me, args| {
                let machine = text(&args[1]);
                let who = target(me, &args[0]);
                let mut buffer = vec![0u8; 64];
                loop {
                    // SAFETY: the name is valid and the buffer is writable for its length.
                    let length = unsafe {
                        (HOST_API.animation_state)(
                            host,
                            who,
                            machine.as_ptr().cast(),
                            machine.len(),
                            buffer.as_mut_ptr().cast(),
                            buffer.len(),
                        )
                    };
                    if length <= buffer.len() {
                        buffer.truncate(length);
                        return Ok(Some(PropertyValue::String(
                            String::from_utf8_lossy(&buffer).into_owned(),
                        )));
                    }
                    buffer.resize(length, 0);
                }
            },
        )
        .at("Animation|Graphs", &["animation_state"]),
        context(
            "animation_event_count",
            pure,
            &[entity()],
            Some(TypeDesc::I32),
            |host, me, args| {
                // SAFETY: context function contract.
                let count = unsafe { (HOST_API.animation_event_count)(host, target(me, &args[0])) };
                Ok(Some(PropertyValue::I32(
                    i32::try_from(count).unwrap_or(i32::MAX),
                )))
            },
        )
        .at("Animation|Events", &["animation_event_count"]),
        context(
            "animation_event_name",
            pure,
            &[entity(), ("index", TypeDesc::I32)],
            Some(TypeDesc::String),
            |host, me, args| {
                // SAFETY: context function contract.
                let event = unsafe { animation_event(host, target(me, &args[0]), &args[1]) };
                Ok(Some(PropertyValue::String(
                    event.map(|(_, name)| name).unwrap_or_default(),
                )))
            },
        )
        .at("Animation|Events", &["animation_event"]),
        context(
            "animation_event_clip",
            pure,
            &[entity(), ("index", TypeDesc::I32)],
            Some(TypeDesc::String),
            |host, me, args| {
                // SAFETY: context function contract.
                let event = unsafe { animation_event(host, target(me, &args[0]), &args[1]) };
                Ok(Some(PropertyValue::String(
                    event.map(|(clip, _)| clip).unwrap_or_default(),
                )))
            },
        )
        .at("Animation|Events", &["animation_event"]),
        context(
            "animation_event_fired",
            pure,
            &[entity(), ("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, me, args| {
                // SAFETY: context function contract.
                let fired = unsafe { fired(host, target(me, &args[0]), text(&args[1])) };
                Ok(Some(PropertyValue::Bool(fired)))
            },
        )
        .at(
            "Animation|Events",
            &["animation_event_count", "animation_event"],
        ),
        context(
            "set_ik_target",
            impure,
            &[
                entity(),
                ("chain", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("weight", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let chain = text(&args[1]);
                let [x, y, z, _] = vec(&args[2]);
                // SAFETY: the name and the vector are valid for the call; a null rotation
                // leaves the end's rotation to the animation.
                let status = unsafe {
                    (HOST_API.ik_set_target)(
                        host,
                        target(me, &args[0]),
                        chain.as_ptr().cast(),
                        chain.len(),
                        &AckeeVec3 { x, y, z },
                        std::ptr::null(),
                        float(&args[3]),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's rig has no chain `{chain}`"))
                }
            },
        )
        .at("Characters|IK", &["ik_set_target"]),
        context(
            "set_ik_target_rotated",
            impure,
            &[
                entity(),
                ("chain", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("weight", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let chain = text(&args[1]);
                let [x, y, z, _] = vec(&args[2]);
                let [qx, qy, qz, qw] = vec(&args[3]);
                // SAFETY: the name and both values are valid for the call.
                let status = unsafe {
                    (HOST_API.ik_set_target)(
                        host,
                        target(me, &args[0]),
                        chain.as_ptr().cast(),
                        chain.len(),
                        &AckeeVec3 { x, y, z },
                        &AckeeQuat {
                            x: qx,
                            y: qy,
                            z: qz,
                            w: qw,
                        },
                        float(&args[4]),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's rig has no chain `{chain}`"))
                }
            },
        )
        .at("Characters|IK", &["ik_set_target"]),
        context(
            "clear_ik_target",
            impure,
            &[entity(), ("chain", TypeDesc::String)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                unsafe {
                    named(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        "rig chain",
                        HOST_API.ik_clear_target,
                    )
                }
            },
        )
        .at("Characters|IK", &["ik_clear_target"]),
        context(
            "set_ik_target_socket",
            impure,
            &[
                entity(),
                ("chain", TypeDesc::String),
                ("other", TypeDesc::Entity),
                ("socket", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let chain = text(&args[1]);
                let socket = text(&args[3]);
                let other = match args[2] {
                    PropertyValue::Entity(bits) if bits != 0 => {
                        to_abi_entity(Entity::from_bits(bits))
                    }
                    _ => return Err("`other` must be an entity".into()),
                };
                // SAFETY: both names are valid for the call.
                let status = unsafe {
                    (HOST_API.ik_set_target_socket)(
                        host,
                        target(me, &args[0]),
                        chain.as_ptr().cast(),
                        chain.len(),
                        other,
                        socket.as_ptr().cast(),
                        socket.len(),
                        float(&args[4]),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's rig has no chain `{chain}`"))
                }
            },
        )
        .at("Characters|IK", &["ik_set_target_socket"]),
        context(
            "look_at",
            impure,
            &[
                entity(),
                ("chain", TypeDesc::String),
                ("target", TypeDesc::Vec3),
                ("weight", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let chain = text(&args[1]);
                let [x, y, z, _] = vec(&args[2]);
                // SAFETY: the name and the vector are valid for the call.
                let status = unsafe {
                    (HOST_API.look_at)(
                        host,
                        target(me, &args[0]),
                        chain.as_ptr().cast(),
                        chain.len(),
                        &AckeeVec3 { x, y, z },
                        float(&args[3]),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's rig has no look-at chain `{chain}`"))
                }
            },
        )
        .at("Characters|IK", &["look_at"]),
        context(
            "clear_look_at",
            impure,
            &[entity(), ("chain", TypeDesc::String)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                unsafe {
                    named(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        "rig",
                        HOST_API.look_at_clear,
                    )
                }
            },
        )
        .at("Characters|IK", &["look_at_clear"]),
        context(
            "set_foot_placement",
            impure,
            &[entity(), ("enabled", TypeDesc::Bool)],
            None,
            |host, me, args| {
                let enabled = matches!(args[1], PropertyValue::Bool(true));
                // SAFETY: context function contract.
                let status =
                    unsafe { (HOST_API.foot_placement_set)(host, target(me, &args[0]), enabled) };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err("the entity has no rig".into())
                }
            },
        )
        .at("Characters|IK", &["foot_placement_set"]),
        context(
            "socket_position",
            pure,
            &[entity(), ("socket", TypeDesc::String)],
            Some(TypeDesc::Vec3),
            |host, me, args| {
                // SAFETY: context function contract.
                let (position, _) = unsafe { socket(host, target(me, &args[0]), text(&args[1])) }?;
                Ok(Some(PropertyValue::Vec3([
                    position.x, position.y, position.z,
                ])))
            },
        )
        .at("Characters|Sockets", &["socket_transform"]),
        context(
            "socket_rotation",
            pure,
            &[entity(), ("socket", TypeDesc::String)],
            Some(TypeDesc::Quat),
            |host, me, args| {
                // SAFETY: context function contract.
                let (_, rotation) = unsafe { socket(host, target(me, &args[0]), text(&args[1])) }?;
                Ok(Some(PropertyValue::Quat([
                    rotation.x, rotation.y, rotation.z, rotation.w,
                ])))
            },
        )
        .at("Characters|Sockets", &["socket_transform"]),
        context(
            "set_morph_weight",
            impure,
            &[
                entity(),
                ("target", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let status = unsafe {
                    (HOST_API.morph_set_weight)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[2]),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's model has no blendshape `{name}`"))
                }
            },
        )
        .at("Characters|Faces", &["morph_set_weight"]),
        context(
            "morph_weight",
            pure,
            &[entity(), ("target", TypeDesc::String)],
            Some(TypeDesc::F32),
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let weight = unsafe {
                    (HOST_API.morph_get_weight)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                    )
                };
                Ok(Some(PropertyValue::F32(weight)))
            },
        )
        .at("Characters|Faces", &["morph_get_weight"]),
        context(
            "set_face_weight",
            impure,
            &[
                entity(),
                ("shape", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            None,
            |host, me, args| {
                let name = text(&args[1]);
                // SAFETY: the name is valid for the call.
                let status = unsafe {
                    (HOST_API.face_set_weight)(
                        host,
                        target(me, &args[0]),
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[2]),
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's face has no ARKit shape `{name}`"))
                }
            },
        )
        .at("Characters|Faces", &["face_set_weight"]),
        context(
            "play_face_performance",
            impure,
            &[
                entity(),
                ("path", TypeDesc::Asset),
                ("looping", TypeDesc::Bool),
            ],
            None,
            |host, me, args| {
                let path = text(&args[1]);
                let looping = matches!(args[2], PropertyValue::Bool(true));
                // SAFETY: the path is valid for the call.
                let status = unsafe {
                    (HOST_API.face_play_performance)(
                        host,
                        target(me, &args[0]),
                        path.as_ptr().cast(),
                        path.len(),
                        looping,
                    )
                };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity's face cannot play `{path}`"))
                }
            },
        )
        .at("Characters|Faces", &["face_play_performance"]),
        context("stop_face", impure, &[entity()], None, |host, me, args| {
            // SAFETY: context function contract.
            let status = unsafe { (HOST_API.face_stop)(host, target(me, &args[0])) };
            if status == ACKEE_OK {
                Ok(None)
            } else {
                Err("the entity has no face".into())
            }
        })
        .at("Characters|Faces", &["face_stop"]),
        context(
            "set_character_variant",
            impure,
            &[entity(), ("variant", TypeDesc::String)],
            None,
            |host, me, args| {
                // SAFETY: context function contract.
                unsafe {
                    named(
                        host,
                        target(me, &args[0]),
                        text(&args[1]),
                        "character variant",
                        HOST_API.character_set_variant,
                    )
                }
            },
        )
        .at("Characters", &["character_set_variant"]),
        // The weather. Neither of these takes an entity: there is one wind for the world, so a
        // `Target` pin would offer a choice that does not exist.
        context(
            "set_wind",
            impure,
            &[("wind", TypeDesc::Vec3)],
            None,
            |host, _me, args| {
                let [x, y, z, _] = vec(&args[0]);
                // SAFETY: the pointer is to a local that outlives the call.
                let status = unsafe { (HOST_API.wind_set)(host, &AckeeVec3 { x, y, z }) };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err("the wind has to be a finite vector".into())
                }
            },
        )
        .at("Weather|Wind", &["wind_set"]),
        context(
            "wind",
            pure,
            &[],
            Some(TypeDesc::Vec3),
            |host, _me, _args| {
                let mut out = AckeeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                };
                // SAFETY: the output is writable.
                unsafe { (HOST_API.wind_get)(host, &mut out) };
                Ok(Some(PropertyValue::Vec3([out.x, out.y, out.z])))
            },
        )
        .at("Weather|Wind", &["wind_get"]),
    ]);
    natives
}

/// The weather's fields, as the ten floats an [`AckeeWeather`] carries them in, in the order
/// the enum pin numbers them.
fn weather_fields(weather: &mut AckeeWeather) -> [&mut f32; 10] {
    [
        &mut weather.cloud_cover,
        &mut weather.precipitation_intensity,
        &mut weather.wetness,
        &mut weather.snow_cover,
        &mut weather.fog_density,
        &mut weather.wind_direction,
        &mut weather.wind_speed,
        &mut weather.wind_gustiness,
        &mut weather.lightning_rate,
        &mut weather.temperature,
    ]
}

/// The field an enum pin names.
fn weather_field(value: &PropertyValue) -> Result<usize, String> {
    let index = match value {
        PropertyValue::Enum(v) | PropertyValue::I32(v) => *v,
        _ => return Err("that is not a weather field".into()),
    };
    usize::try_from(index)
        .ok()
        .filter(|index| *index < WeatherField::ALL.len())
        .ok_or_else(|| format!("there is no weather field {index}"))
}

/// The weather in force, or the reason there is none.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn read_weather(host: *mut c_void) -> Result<AckeeWeather, String> {
    let mut out = AckeeWeather::default();
    // SAFETY: the output is writable.
    if unsafe { (HOST_API.weather_get)(host, &mut out) } {
        Ok(out)
    } else {
        Err("this scene has no weather".into())
    }
}

/// The weather nodes, in a stable order.
///
/// None of them takes an entity. The weather is one thing for the world, so a `Target` pin
/// would offer a choice that does not exist — the same reason `set_wind` has none.
fn weather_natives() -> Vec<Native> {
    let pure = FunctionFlags::PURE;
    let impure = FunctionFlags::default();
    let field = || {
        (
            "field",
            TypeDesc::Enum(crate::api_weather::weather_field_enum()),
        )
    };
    vec![
        context(
            "weather_field",
            pure,
            &[field()],
            Some(TypeDesc::F32),
            |host, _me, args| {
                let index = weather_field(&args[0])?;
                // SAFETY: context function contract.
                let mut weather = unsafe { read_weather(host) }?;
                let value = *weather_fields(&mut weather)[index];
                Ok(Some(PropertyValue::F32(value)))
            },
        )
        .at("Weather", &["weather_get"]),
        context(
            "weather_set_field",
            impure,
            &[
                field(),
                ("value", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            None,
            |host, _me, args| {
                let index = weather_field(&args[0])?;
                // SAFETY: context function contract.
                let mut weather = unsafe { read_weather(host) }?;
                *weather_fields(&mut weather)[index] = float(&args[1]);
                // Every other field asks for what it already has, which is what the one
                // `weather_set` call the ABI has does: a walk in flight on another field ends
                // where it has got to. A graph that wants a storm rolling in sets the whole
                // thing with a preset rather than a field at a time.
                // SAFETY: the pointer is to a local that outlives the call.
                let ok = unsafe { (HOST_API.weather_set)(host, &weather, float(&args[2])) };
                if ok {
                    Ok(None)
                } else {
                    Err("only the server or a standalone game sets the weather".into())
                }
            },
        )
        .at("Weather", &["weather_get", "weather_set"]),
        context(
            "weather_set_preset",
            impure,
            &[("preset", TypeDesc::String), ("seconds", TypeDesc::F32)],
            None,
            |host, _me, args| {
                let name = text(&args[0]);
                // SAFETY: the name is valid for the call.
                let ok = unsafe {
                    (HOST_API.weather_set_preset)(
                        host,
                        name.as_ptr().cast(),
                        name.len(),
                        float(&args[1]),
                    )
                };
                if ok {
                    Ok(None)
                } else {
                    Err(format!(
                        "the weather preset `{name}` cannot be applied here"
                    ))
                }
            },
        )
        .at("Weather", &["weather_set_preset"]),
        context(
            "time_of_day",
            pure,
            &[],
            Some(TypeDesc::F32),
            |host, _me, _args| {
                // SAFETY: context function contract.
                let hours = unsafe { (HOST_API.time_of_day_get)(host) };
                Ok(Some(PropertyValue::F32(hours)))
            },
        )
        .at("Weather|Time of Day", &["time_of_day_get"]),
        context(
            "set_time_of_day",
            impure,
            &[("hours", TypeDesc::F32)],
            None,
            |host, _me, args| {
                // SAFETY: context function contract.
                let ok = unsafe { (HOST_API.time_of_day_set)(host, float(&args[0])) };
                if ok {
                    Ok(None)
                } else {
                    Err("only the server or a standalone game moves the clock".into())
                }
            },
        )
        .at("Weather|Time of Day", &["time_of_day_set"]),
        context(
            "sun_direction",
            pure,
            &[],
            Some(TypeDesc::Vec3),
            |host, _me, _args| {
                let mut out = AckeeVec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                };
                // SAFETY: the output is writable.
                unsafe { (HOST_API.sun_direction)(host, &mut out) };
                Ok(Some(PropertyValue::Vec3([out.x, out.y, out.z])))
            },
        )
        .at("Weather|Time of Day", &["sun_direction"]),
        context(
            "sound_play_loop",
            impure,
            &[("sound", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            Some(TypeDesc::I32),
            |host, _me, args| {
                let path = text(&args[0]);
                // SAFETY: the path is valid for the call.
                let handle = unsafe {
                    (HOST_API.sound_play_loop)(
                        host,
                        path.as_ptr().cast(),
                        path.len(),
                        float(&args[1]),
                    )
                };
                // An i32 rather than a u32 because a graph's integer is an i32; the host
                // hands out handles from one, so it would take two billion loops to notice.
                Ok(Some(PropertyValue::I32(handle as i32)))
            },
        )
        .at("Audio|Loops", &["sound_play_loop"]),
        context(
            "sound_set_volume",
            impure,
            &[("sound", TypeDesc::I32), ("volume", TypeDesc::F32)],
            None,
            |host, _me, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.sound_set_volume)(host, handle(&args[0]), float(&args[1])) };
                Ok(None)
            },
        )
        .at("Audio|Loops", &["sound_set_volume"]),
        context(
            "sound_stop",
            impure,
            &[("sound", TypeDesc::I32), ("seconds", TypeDesc::F32)],
            None,
            |host, _me, args| {
                // SAFETY: context function contract.
                unsafe { (HOST_API.sound_stop)(host, handle(&args[0]), float(&args[1])) };
                Ok(None)
            },
        )
        .at("Audio|Loops", &["sound_stop"]),
        // ABI 1.19: reverb on a bus. The bus is its `ACKEE_BUS_*` number (0 master, 1
        // ambience, 2 effects, 3 music); a number that names none answers false.
        context(
            "sound_set_reverb",
            impure,
            &[
                ("bus", TypeDesc::I32),
                ("mix", TypeDesc::F32),
                ("feedback", TypeDesc::F32),
                ("damping", TypeDesc::F32),
                ("pre_delay", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, _me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sound_set_reverb)(
                        host,
                        handle(&args[0]),
                        float(&args[1]),
                        float(&args[2]),
                        float(&args[3]),
                        float(&args[4]),
                        float(&args[5]),
                    )
                };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Audio|Reverb", &["sound_set_reverb"]),
        context(
            "sound_clear_reverb",
            impure,
            &[("bus", TypeDesc::I32), ("seconds", TypeDesc::F32)],
            Some(TypeDesc::Bool),
            |host, _me, args| {
                // SAFETY: context function contract.
                let status = unsafe {
                    (HOST_API.sound_clear_reverb)(host, handle(&args[0]), float(&args[1]))
                };
                Ok(Some(PropertyValue::Bool(status == ACKEE_OK)))
            },
        )
        .at("Audio|Reverb", &["sound_clear_reverb"]),
    ]
}

/// A sound handle from an integer pin. A negative one names no loop, which the host ignores.
fn handle(value: &PropertyValue) -> u32 {
    match value {
        PropertyValue::I32(v) => u32::try_from(*v).unwrap_or(0),
        PropertyValue::U32(v) => *v,
        _ => 0,
    }
}

/// One socket's world transform, or the reason there is none.
///
/// # Safety
/// As for [`ContextFn`].
unsafe fn socket(
    host: *mut c_void,
    entity: AckeeEntity,
    name: &str,
) -> Result<(AckeeVec3, AckeeQuat), String> {
    let mut position = AckeeVec3::default();
    let mut rotation = AckeeQuat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };
    // SAFETY: the name is valid for the call and both outputs are writable.
    let status = unsafe {
        (HOST_API.socket_transform)(
            host,
            entity,
            name.as_ptr().cast(),
            name.len(),
            &mut position,
            &mut rotation,
        )
    };
    if status == ACKEE_OK {
        Ok((position, rotation))
    } else {
        Err(format!("the entity has no socket `{name}`"))
    }
}

/// Every context function, in a stable order.
pub(crate) fn natives() -> Vec<Native> {
    let pure = FunctionFlags::PURE;
    let impure = FunctionFlags::default();
    let entity = || ("entity", TypeDesc::Entity);
    let mut natives = vec![
        context(
            "axis",
            pure,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::F32),
            |host, _, args| {
                // SAFETY: context function contract.
                let value = unsafe { with_name(host, text(&args[0]), HOST_API.axis_value) };
                Ok(Some(PropertyValue::F32(value)))
            },
        )
        .at("Input|Actions", &["axis_value"]),
        context(
            "action_pressed",
            pure,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let value = unsafe { with_name(host, text(&args[0]), HOST_API.action_pressed) };
                Ok(Some(PropertyValue::Bool(value)))
            },
        )
        .at("Input|Actions", &["action_pressed"]),
        context(
            "action_down",
            pure,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
            |host, _, args| {
                // SAFETY: context function contract.
                let value = unsafe { with_name(host, text(&args[0]), HOST_API.action_down) };
                Ok(Some(PropertyValue::Bool(value)))
            },
        )
        .at("Input|Actions", &["action_down"]),
        // A debug line this frame (ABI 1.22): the graph's way to `debug_line`.
        context(
            "debug_line",
            impure,
            &[
                ("from", TypeDesc::Vec3),
                ("to", TypeDesc::Vec3),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let point = |value: &PropertyValue| {
                    let [x, y, z, _] = vec(value);
                    AckeeVec3 { x, y, z }
                };
                let (from, to) = (point(&args[0]), point(&args[1]));
                let [r, g, b, a] = vec(&args[2]);
                let color = AckeeColor { r, g, b, a };
                let on_top = matches!(args[3], PropertyValue::Bool(true));
                // SAFETY: context function contract; the three values are readable.
                unsafe { (HOST_API.debug_line)(host, &from, &to, &color, on_top) };
                Ok(None)
            },
        )
        .at("Debug", &["debug_line"]),
        // The SDKs' debug shapes (Phase 36d), drawn here as the SDKs draw them: out of
        // `debug_line` calls, with the same arithmetic (`crate::debug_shapes`).
        context(
            "debug_box",
            impure,
            &[
                ("center", TypeDesc::Vec3),
                ("half_extents", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let lines =
                    crate::debug_shapes::boxed(point3(&args[0]), point3(&args[1]), vec(&args[2]));
                // SAFETY: context function contract.
                unsafe { draw_lines(host, &lines, &args[3], &args[4]) };
                Ok(None)
            },
        )
        .at("Debug", &["debug_line"]),
        context(
            "debug_sphere",
            impure,
            &[
                ("center", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let lines = crate::debug_shapes::sphere(point3(&args[0]), float(&args[1]));
                // SAFETY: context function contract.
                unsafe { draw_lines(host, &lines, &args[2], &args[3]) };
                Ok(None)
            },
        )
        .at("Debug", &["debug_line"]),
        context(
            "debug_capsule",
            impure,
            &[
                ("a", TypeDesc::Vec3),
                ("b", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let lines = crate::debug_shapes::capsule(
                    point3(&args[0]),
                    point3(&args[1]),
                    float(&args[2]),
                );
                // SAFETY: context function contract.
                unsafe { draw_lines(host, &lines, &args[3], &args[4]) };
                Ok(None)
            },
        )
        .at("Debug", &["debug_line"]),
        context(
            "debug_circle",
            impure,
            &[
                ("center", TypeDesc::Vec3),
                ("u", TypeDesc::Vec3),
                ("v", TypeDesc::Vec3),
                ("radius", TypeDesc::F32),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let lines = crate::debug_shapes::circle(
                    point3(&args[0]),
                    point3(&args[1]),
                    point3(&args[2]),
                    float(&args[3]),
                );
                // SAFETY: context function contract.
                unsafe { draw_lines(host, &lines, &args[4], &args[5]) };
                Ok(None)
            },
        )
        .at("Debug", &["debug_line"]),
        context(
            "debug_arrow",
            impure,
            &[
                ("from", TypeDesc::Vec3),
                ("to", TypeDesc::Vec3),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
            |host, _, args| {
                let lines = crate::debug_shapes::arrow(point3(&args[0]), point3(&args[1]));
                // SAFETY: context function contract.
                unsafe { draw_lines(host, &lines, &args[2], &args[3]) };
                Ok(None)
            },
        )
        .at("Debug", &["debug_line"]),
        context("elapsed", pure, &[], Some(TypeDesc::F64), |host, _, _| {
            // SAFETY: context function contract.
            let value = unsafe { (HOST_API.time_elapsed)(host) };
            Ok(Some(PropertyValue::F64(value)))
        })
        .at("Time", &["time_elapsed"]),
        context("random", impure, &[], Some(TypeDesc::F64), |host, _, _| {
            // SAFETY: context function contract.
            let value = unsafe { (HOST_API.random)(host) };
            Ok(Some(PropertyValue::F64(value)))
        })
        .at("Math|Random", &["random"]),
        context(
            "entity_name",
            pure,
            &[entity()],
            Some(TypeDesc::String),
            |host, me, args| {
                let who = target(me, &args[0]);
                let mut buffer = vec![0u8; 64];
                loop {
                    // SAFETY: the buffer is writable for its length.
                    let length = unsafe {
                        (HOST_API.entity_name)(host, who, buffer.as_mut_ptr().cast(), buffer.len())
                    };
                    if length <= buffer.len() {
                        buffer.truncate(length);
                        return Ok(Some(PropertyValue::String(
                            String::from_utf8_lossy(&buffer).into_owned(),
                        )));
                    }
                    buffer.resize(length, 0);
                }
            },
        )
        .at("Entities", &["entity_name"]),
        context(
            "overlaps",
            pure,
            &[entity()],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
            |host, me, args| {
                let who = target(me, &args[0]);
                // SAFETY: counting with no output buffer.
                let count = unsafe { (HOST_API.overlaps)(host, who, std::ptr::null_mut(), 0) };
                let mut entities = vec![AckeeEntity::default(); count as usize];
                // SAFETY: the buffer holds `count` entities.
                let written =
                    unsafe { (HOST_API.overlaps)(host, who, entities.as_mut_ptr(), count) };
                entities.truncate(written.min(count) as usize);
                Ok(Some(PropertyValue::Array(
                    entities
                        .into_iter()
                        .map(|e| PropertyValue::Entity(from_abi_entity(e).to_bits()))
                        .collect(),
                )))
            },
        )
        .at("Physics|Queries", &["overlaps"]),
        context("despawn", impure, &[entity()], None, |host, me, args| {
            // SAFETY: context function contract.
            let status = unsafe { (HOST_API.despawn)(host, target(me, &args[0])) };
            if status == ACKEE_OK {
                Ok(None)
            } else {
                Err("the entity isn't alive".into())
            }
        })
        .at("Entities", &["despawn"]),
        context(
            "location",
            pure,
            &[entity()],
            Some(TypeDesc::Vec3),
            |host, me, args| {
                // SAFETY: context function contract.
                let t = unsafe { transform(host, target(me, &args[0])) }?.translation;
                Ok(Some(PropertyValue::Vec3([t.x, t.y, t.z])))
            },
        )
        .at("Transform", &["get_transform"]),
        context(
            "rotation",
            pure,
            &[entity()],
            Some(TypeDesc::Quat),
            |host, me, args| {
                // SAFETY: context function contract.
                let r = unsafe { transform(host, target(me, &args[0])) }?.rotation;
                Ok(Some(PropertyValue::Quat([r.x, r.y, r.z, r.w])))
            },
        )
        .at("Transform", &["get_transform"]),
        context(
            "set_location",
            impure,
            &[entity(), ("location", TypeDesc::Vec3)],
            None,
            |host, me, args| {
                let [x, y, z, _] = vec(&args[1]);
                // SAFETY: context function contract.
                unsafe {
                    modify_transform(host, target(me, &args[0]), |t| {
                        t.translation = AckeeVec3 { x, y, z };
                    })
                }
            },
        )
        .at("Transform", &["get_transform", "set_transform"]),
        context(
            "set_rotation",
            impure,
            &[entity(), ("rotation", TypeDesc::Quat)],
            None,
            |host, me, args| {
                let [x, y, z, w] = vec(&args[1]);
                // SAFETY: context function contract.
                unsafe {
                    modify_transform(host, target(me, &args[0]), |t| {
                        t.rotation = AckeeQuat { x, y, z, w };
                    })
                }
            },
        )
        .at("Transform", &["get_transform", "set_transform"]),
        context(
            "move_character",
            impure,
            &[
                entity(),
                ("desired", TypeDesc::Vec3),
                ("delta_seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
            |host, me, args| {
                let [x, y, z, _] = vec(&args[1]);
                let mut out = AckeeCharacterMove::default();
                // SAFETY: the vector is readable and `out` writable.
                let status = unsafe {
                    (HOST_API.move_character)(
                        host,
                        target(me, &args[0]),
                        &AckeeVec3 { x, y, z },
                        float(&args[2]),
                        &mut out,
                    )
                };
                if status == ACKEE_OK {
                    Ok(Some(PropertyValue::Bool(out.grounded)))
                } else {
                    Err("the entity has no character controller".into())
                }
            },
        )
        .at("Physics|Characters", &["move_character"]),
        context(
            "play_animation",
            impure,
            &[
                entity(),
                ("clip", TypeDesc::String),
                ("blend_seconds", TypeDesc::F32),
                ("looping", TypeDesc::Bool),
            ],
            None,
            |host, me, args| {
                let clip = text(&args[1]);
                let looping = matches!(args[3], PropertyValue::Bool(true));
                // SAFETY: the name is valid for the call.
                let status = unsafe {
                    (HOST_API.animation_play)(
                        host,
                        target(me, &args[0]),
                        clip.as_ptr().cast(),
                        clip.len(),
                        float(&args[2]),
                        looping,
                    )
                };
                // An entity that cannot play the clip (no animator, or no such clip) is not an
                // error that stops the chain: `play_animation` in Rust and C++ answers false and
                // goes on, and so does the node (ABI 1.51's "Has Clip" tells the two apart).
                let _ = status;
                Ok(None)
            },
        )
        .at("Animation", &["animation_play"]),
        context(
            "ui_screen_size",
            pure,
            &[],
            Some(TypeDesc::Vec2),
            |host, _, _| {
                let mut out = AckeeVec2::default();
                // SAFETY: `out` is writable.
                unsafe { (HOST_API.ui_screen_size)(host, &mut out) };
                Ok(Some(PropertyValue::Vec2([out.x, out.y])))
            },
        )
        .at("UI", &["ui_screen_size"]),
        context(
            "ui_rect",
            impure,
            &[("rect", TypeDesc::Vec4), ("color", TypeDesc::Color)],
            None,
            |host, _, args| {
                let [x, y, width, height] = vec(&args[0]);
                let [r, g, b, a] = vec(&args[1]);
                // SAFETY: both values are readable.
                unsafe {
                    (HOST_API.ui_rect)(
                        host,
                        &AckeeRect {
                            x,
                            y,
                            width,
                            height,
                        },
                        &AckeeColor { r, g, b, a },
                    );
                }
                Ok(None)
            },
        )
        .at("UI", &["ui_rect"]),
        context(
            "ui_text",
            impure,
            &[
                ("position", TypeDesc::Vec2),
                ("size", TypeDesc::F32),
                ("text", TypeDesc::String),
                ("color", TypeDesc::Color),
                ("align", TypeDesc::I32),
            ],
            None,
            |host, _, args| {
                let [x, y, _, _] = vec(&args[0]);
                let [r, g, b, a] = vec(&args[3]);
                let value = text(&args[2]);
                let align = match args[4] {
                    PropertyValue::I32(align) => u32::try_from(align).unwrap_or(0),
                    _ => 0,
                };
                // SAFETY: the color and text are readable for the call.
                unsafe {
                    (HOST_API.ui_text)(
                        host,
                        x,
                        y,
                        float(&args[1]),
                        &AckeeColor { r, g, b, a },
                        align,
                        value.as_ptr().cast(),
                        value.len(),
                    );
                }
                Ok(None)
            },
        )
        .at("UI", &["ui_text"]),
        context(
            "save_game",
            impure,
            &[("slot", TypeDesc::String)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe { with_name(host, text(&args[0]), HOST_API.request_save) };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err("the game can't be saved".into())
                }
            },
        )
        .at("Game|Saves", &["request_save"]),
        context(
            "load_game",
            impure,
            &[("slot", TypeDesc::String)],
            None,
            |host, _, args| {
                // SAFETY: context function contract.
                let status = unsafe { with_name(host, text(&args[0]), HOST_API.request_load) };
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err("the game can't be loaded".into())
                }
            },
        )
        .at("Game|Saves", &["request_load"]),
    ];
    natives.extend(character_natives());
    natives.extend(weather_natives());
    natives
}
