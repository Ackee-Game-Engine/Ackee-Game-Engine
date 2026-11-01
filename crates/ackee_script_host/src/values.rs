//! Converting between `AckeeValue` and reflected values.

use ackee_abi_core::Value;
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_script_api::*;

/// Reads an ABI value expected to have type `ty`. `None` if its type differs or text isn't
/// UTF-8. Enum values are not checked against the enum here (see `PropertyValue::matches`).
///
/// # Safety
/// `value`'s string member, if it is a string, must be valid for its length.
pub(crate) unsafe fn from_abi_value(value: &AckeeValue, ty: &TypeDesc) -> Option<PropertyValue> {
    if value.type_ != ty.kind() as u32 {
        return None;
    }
    // SAFETY: `type_` selects the initialized member (module contract).
    unsafe {
        let d = &value.data;
        Some(match ty {
            TypeDesc::Bool => PropertyValue::Bool(d.boolean),
            TypeDesc::I32 => PropertyValue::I32(d.i32_),
            TypeDesc::I64 => PropertyValue::I64(d.i64_),
            TypeDesc::U32 => PropertyValue::U32(d.u32_),
            TypeDesc::U64 => PropertyValue::U64(d.u64_),
            TypeDesc::F32 => PropertyValue::F32(d.f32_),
            TypeDesc::F64 => PropertyValue::F64(d.f64_),
            TypeDesc::Vec2 => PropertyValue::Vec2([d.vec2.x, d.vec2.y]),
            TypeDesc::Vec3 => PropertyValue::Vec3([d.vec3.x, d.vec3.y, d.vec3.z]),
            TypeDesc::Vec4 => PropertyValue::Vec4(d.vec4),
            TypeDesc::Quat => PropertyValue::Quat(d.vec4),
            TypeDesc::Color => PropertyValue::Color(d.vec4),
            TypeDesc::Entity => PropertyValue::Entity(
                (u64::from(d.entity.generation) << 32) | u64::from(d.entity.index),
            ),
            TypeDesc::Enum(_) => PropertyValue::Enum(d.i32_),
            TypeDesc::String | TypeDesc::Asset => {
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
                if matches!(ty, TypeDesc::String) {
                    PropertyValue::String(text)
                } else {
                    PropertyValue::Asset(text)
                }
            }
            TypeDesc::Mat4
            | TypeDesc::Struct(_)
            | TypeDesc::Array(_)
            | TypeDesc::FixedArray(..) => {
                return None;
            }
        })
    }
}

/// A module's value, read by its tag ([`ackee_abi_core::Value`]), as a reflected value of type
/// `ty`: [`from_abi_value`] without the raw read. `None` if the tag is not `ty`'s.
pub(crate) fn property_of(value: Value<'_>, ty: &TypeDesc) -> Option<PropertyValue> {
    Some(match (value, ty) {
        (Value::Bool(v), TypeDesc::Bool) => PropertyValue::Bool(v),
        (Value::I32(v), TypeDesc::I32) => PropertyValue::I32(v),
        (Value::I64(v), TypeDesc::I64) => PropertyValue::I64(v),
        (Value::U32(v), TypeDesc::U32) => PropertyValue::U32(v),
        (Value::U64(v), TypeDesc::U64) => PropertyValue::U64(v),
        (Value::F32(v), TypeDesc::F32) => PropertyValue::F32(v),
        (Value::F64(v), TypeDesc::F64) => PropertyValue::F64(v),
        (Value::Vec2(v), TypeDesc::Vec2) => PropertyValue::Vec2(v),
        (Value::Vec3(v), TypeDesc::Vec3) => PropertyValue::Vec3(v),
        (Value::Vec4(v), TypeDesc::Vec4) => PropertyValue::Vec4(v),
        (Value::Quat(v), TypeDesc::Quat) => PropertyValue::Quat(v),
        (Value::Color(v), TypeDesc::Color) => PropertyValue::Color(v),
        (Value::Entity(e), TypeDesc::Entity) => {
            PropertyValue::Entity((u64::from(e.generation) << 32) | u64::from(e.index))
        }
        (Value::Enum(v), TypeDesc::Enum(_)) => PropertyValue::Enum(v),
        (Value::String(s), TypeDesc::String) => PropertyValue::String(s.to_owned()),
        (Value::Asset(s), TypeDesc::Asset) => PropertyValue::Asset(s.to_owned()),
        _ => return None,
    })
}

/// The ABI form of a value. Strings borrow from `value`. `None` for values that can't be
/// passed (matrices, structs, arrays).
pub(crate) fn to_abi_value(value: &PropertyValue) -> Option<AckeeValue> {
    let (kind, data) = match value {
        PropertyValue::Bool(v) => (ACKEE_PROPERTY_BOOL, AckeeValueData { boolean: *v }),
        PropertyValue::I32(v) => (ACKEE_PROPERTY_I32, AckeeValueData { i32_: *v }),
        PropertyValue::I64(v) => (ACKEE_PROPERTY_I64, AckeeValueData { i64_: *v }),
        PropertyValue::U32(v) => (ACKEE_PROPERTY_U32, AckeeValueData { u32_: *v }),
        PropertyValue::U64(v) => (ACKEE_PROPERTY_U64, AckeeValueData { u64_: *v }),
        PropertyValue::F32(v) => (ACKEE_PROPERTY_F32, AckeeValueData { f32_: *v }),
        PropertyValue::F64(v) => (ACKEE_PROPERTY_F64, AckeeValueData { f64_: *v }),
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
        PropertyValue::Vec4(v) => (ACKEE_PROPERTY_VEC4, AckeeValueData { vec4: *v }),
        PropertyValue::Quat(v) => (ACKEE_PROPERTY_QUAT, AckeeValueData { vec4: *v }),
        PropertyValue::Color(v) => (ACKEE_PROPERTY_COLOR, AckeeValueData { vec4: *v }),
        PropertyValue::Entity(bits) => (
            ACKEE_PROPERTY_ENTITY,
            AckeeValueData {
                entity: AckeeEntity {
                    index: *bits as u32,
                    generation: (*bits >> 32) as u32,
                },
            },
        ),
        PropertyValue::Enum(v) => (ACKEE_PROPERTY_ENUM, AckeeValueData { i32_: *v }),
        PropertyValue::String(s) | PropertyValue::Asset(s) => (
            if matches!(value, PropertyValue::String(_)) {
                ACKEE_PROPERTY_STRING
            } else {
                ACKEE_PROPERTY_ASSET
            },
            AckeeValueData {
                string: AckeeStr {
                    data: s.as_ptr().cast(),
                    length: s.len(),
                },
            },
        ),
        PropertyValue::Mat4(_) | PropertyValue::Array(_) | PropertyValue::Struct(_) => {
            return None;
        }
    };
    Some(AckeeValue {
        type_: kind,
        _reserved: 0,
        data,
    })
}
