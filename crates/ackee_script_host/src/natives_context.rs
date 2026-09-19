//! Engine functions that act for the component calling them: input, the entity's transform
//! and character controller, animation, overlaps, despawns, UI and saves. Graphs reach them
//! as `native.*` nodes; each goes through the same module API function C++ and Rust code
//! calls, so a graph gets exactly what the SDKs get (networked input, deferred despawns,
//! world-space transforms).
//!
//! An entity argument of 0 (a pin's default) means the calling component's entity.

use std::ffi::c_void;

use ackee_ecs::Entity;
use ackee_reflect::{FunctionFlags, PropertyValue, TypeDesc};
use ackee_script_api::{
    ACKEE_OK, AckeeCharacterMove, AckeeColor, AckeeEntity, AckeeQuat, AckeeRect, AckeeTransform,
    AckeeVec2, AckeeVec3,
};

use crate::api::HOST_API;
use crate::natives::{Native, NativeCall, describe};
use crate::{from_abi_entity, to_abi_entity};

/// # Safety
/// `host` must be the host pointer of a running callback; `entity` is its component's entity.
pub(crate) type ContextFn = unsafe fn(
    host: *mut c_void,
    entity: Entity,
    args: &[PropertyValue],
) -> Result<Option<PropertyValue>, String>;

fn context(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
    call: ContextFn,
) -> Native {
    Native {
        desc: describe(name, flags, params, returns),
        call: NativeCall::Context(call),
    }
}

fn text(value: &PropertyValue) -> &str {
    match value {
        PropertyValue::String(s) | PropertyValue::Asset(s) => s,
        _ => "",
    }
}

fn float(value: &PropertyValue) -> f32 {
    match value {
        PropertyValue::F32(v) => *v,
        _ => 0.0,
    }
}

fn vec(value: &PropertyValue) -> [f32; 4] {
    match value {
        PropertyValue::Vec2([x, y]) => [*x, *y, 0.0, 0.0],
        PropertyValue::Vec3([x, y, z]) => [*x, *y, *z, 0.0],
        PropertyValue::Vec4(v) | PropertyValue::Quat(v) | PropertyValue::Color(v) => *v,
        _ => [0.0; 4],
    }
}

/// The entity an argument names: 0 is the caller's.
fn target(entity: Entity, value: &PropertyValue) -> AckeeEntity {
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

/// Every context function, in a stable order.
pub(crate) fn natives() -> Vec<Native> {
    let pure = FunctionFlags::PURE;
    let impure = FunctionFlags::default();
    let entity = || ("entity", TypeDesc::Entity);
    vec![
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
        ),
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
        ),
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
        ),
        context("elapsed", pure, &[], Some(TypeDesc::F64), |host, _, _| {
            // SAFETY: context function contract.
            let value = unsafe { (HOST_API.time_elapsed)(host) };
            Ok(Some(PropertyValue::F64(value)))
        }),
        context("random", impure, &[], Some(TypeDesc::F64), |host, _, _| {
            // SAFETY: context function contract.
            let value = unsafe { (HOST_API.random)(host) };
            Ok(Some(PropertyValue::F64(value)))
        }),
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
        ),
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
        ),
        context("despawn", impure, &[entity()], None, |host, me, args| {
            // SAFETY: context function contract.
            let status = unsafe { (HOST_API.despawn)(host, target(me, &args[0])) };
            if status == ACKEE_OK {
                Ok(None)
            } else {
                Err("the entity isn't alive".into())
            }
        }),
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
        ),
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
        ),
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
        ),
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
        ),
        // Both at once: one read and one write of the transform instead of two of each, for
        // the graphs that move and turn an entity every tick.
        context(
            "set_pose",
            impure,
            &[
                entity(),
                ("location", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
            ],
            None,
            |host, me, args| {
                let [x, y, z, _] = vec(&args[1]);
                let [qx, qy, qz, qw] = vec(&args[2]);
                // SAFETY: context function contract.
                unsafe {
                    modify_transform(host, target(me, &args[0]), |t| {
                        t.translation = AckeeVec3 { x, y, z };
                        t.rotation = AckeeQuat {
                            x: qx,
                            y: qy,
                            z: qz,
                            w: qw,
                        };
                    })
                }
            },
        ),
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
        ),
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
                if status == ACKEE_OK {
                    Ok(None)
                } else {
                    Err(format!("the entity can't play `{clip}`"))
                }
            },
        ),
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
        ),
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
        ),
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
        ),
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
        ),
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
        ),
    ]
}
