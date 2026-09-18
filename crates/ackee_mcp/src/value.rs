//! Reflected values as JSON.
//!
//! A gameplay property is a [`PropertyValue`] of a [`TypeDesc`]. Clients see it as ordinary
//! JSON — a number, a string, an array of three numbers for a vector, an object for a struct,
//! the variant's name for an enum — and an entity reference as the scene id the hierarchy
//! reports, never the runtime bits behind it.

use ackee_engine::reflect::{FieldMeta, PropertyValue, TypeDesc};
use ackee_engine::scene::format::PropertyLiteral;
use serde_json::{Map, Value, json};

use crate::toolset::ToolError;

/// Translates between an entity's scene id (what clients use) and its runtime bits.
pub trait Entities {
    /// The scene id of an entity's bits, when it has one.
    fn id_of(&self, bits: u64) -> Option<u64>;
    /// The bits of a scene id, when the scene has that entity.
    fn bits_of(&self, id: u64) -> Option<u64>;
}

/// For values that hold no entity references, such as a graph's own constants.
#[derive(Debug, Clone, Copy)]
pub struct NoEntities;

impl Entities for NoEntities {
    fn id_of(&self, _bits: u64) -> Option<u64> {
        None
    }

    fn bits_of(&self, _id: u64) -> Option<u64> {
        None
    }
}

/// The type's name as a client reads it: `f32`, `Vec3`, `array<Stats>`, `DoorMode`.
pub fn type_name(ty: &TypeDesc) -> String {
    match ty {
        TypeDesc::Bool => "bool".into(),
        TypeDesc::I32 => "i32".into(),
        TypeDesc::I64 => "i64".into(),
        TypeDesc::U32 => "u32".into(),
        TypeDesc::U64 => "u64".into(),
        TypeDesc::F32 => "f32".into(),
        TypeDesc::F64 => "f64".into(),
        TypeDesc::Vec2 => "Vec2".into(),
        TypeDesc::Vec3 => "Vec3".into(),
        TypeDesc::Vec4 => "Vec4".into(),
        TypeDesc::Quat => "Quat".into(),
        TypeDesc::Color => "Color".into(),
        TypeDesc::Mat4 => "Mat4".into(),
        TypeDesc::String => "string".into(),
        TypeDesc::Entity => "entity".into(),
        TypeDesc::Asset => "asset".into(),
        TypeDesc::Enum(desc) => desc.name.clone(),
        TypeDesc::Struct(desc) => desc.name.clone(),
        TypeDesc::Array(element) => format!("array<{}>", type_name(element)),
        TypeDesc::FixedArray(element, count) => format!("{}[{count}]", type_name(element)),
    }
}

/// What a client needs to write a value of the type: its name, and, for an enum or a struct,
/// what it is made of.
pub fn type_json(ty: &TypeDesc) -> Value {
    let mut object = Map::new();
    object.insert("name".into(), json!(type_name(ty)));
    match ty {
        TypeDesc::Enum(desc) => {
            let names: Vec<&str> = desc.values.iter().map(|(name, _)| name.as_str()).collect();
            object.insert("values".into(), json!(names));
        }
        TypeDesc::Struct(desc) => {
            let fields: Vec<Value> = desc
                .fields
                .iter()
                .map(|field| json!({ "name": field.name, "type": type_name(&field.ty) }))
                .collect();
            object.insert("fields".into(), json!(fields));
        }
        TypeDesc::Array(element) | TypeDesc::FixedArray(element, _) => {
            object.insert("element".into(), type_json(element));
        }
        _ => {}
    }
    Value::Object(object)
}

/// The inspector's metadata, where there is any.
pub fn meta_json(meta: &FieldMeta) -> Value {
    let mut object = Map::new();
    if let Some((low, high)) = meta.range {
        object.insert("range".into(), json!([low, high]));
    }
    for (key, value) in [
        ("step", meta.step.map(Value::from)),
        ("tooltip", meta.tooltip.clone().map(Value::from)),
        ("category", meta.category.clone().map(Value::from)),
        ("notify", meta.notify.clone().map(Value::from)),
        ("label", meta.label.clone().map(Value::from)),
        ("hint", meta.hint.clone().map(Value::from)),
    ] {
        if let Some(value) = value {
            object.insert(key.into(), value);
        }
    }
    let flags = format!("{:?}", meta.flags);
    if !flags.is_empty() && flags != "FieldFlags(0x0)" {
        object.insert("flags".into(), json!(flags));
    }
    Value::Object(object)
}

/// A value as JSON.
pub fn to_json(value: &PropertyValue, entities: &dyn Entities) -> Value {
    match value {
        PropertyValue::Bool(value) => json!(value),
        PropertyValue::I32(value) => json!(value),
        PropertyValue::I64(value) => json!(value),
        PropertyValue::U32(value) => json!(value),
        PropertyValue::U64(value) => json!(value),
        PropertyValue::F32(value) => json!(value),
        PropertyValue::F64(value) => json!(value),
        PropertyValue::Vec2(values) => json!(values),
        PropertyValue::Vec3(values) => json!(values),
        PropertyValue::Vec4(values) | PropertyValue::Quat(values) => json!(values),
        PropertyValue::Color(values) => json!(values),
        PropertyValue::Mat4(values) => json!(values),
        PropertyValue::String(value) | PropertyValue::Asset(value) => json!(value),
        // Runtime bits mean nothing outside this process; the scene id does.
        PropertyValue::Entity(bits) => match entities.id_of(*bits) {
            Some(id) => json!(id),
            None => Value::Null,
        },
        PropertyValue::Enum(value) => json!(value),
        PropertyValue::Array(values) => {
            json!(
                values
                    .iter()
                    .map(|v| to_json(v, entities))
                    .collect::<Vec<_>>()
            )
        }
        PropertyValue::Struct(fields) => {
            let mut object = Map::new();
            for (name, value) in fields {
                object.insert(name.clone(), to_json(value, entities));
            }
            Value::Object(object)
        }
    }
}

/// The same, with an enum's variant name in place of its number where the type says so.
pub fn to_json_typed(value: &PropertyValue, ty: &TypeDesc, entities: &dyn Entities) -> Value {
    match (value, ty) {
        (PropertyValue::Enum(number), TypeDesc::Enum(desc)) => match desc.name_of(*number) {
            Some(name) => json!(name),
            None => json!(number),
        },
        (PropertyValue::Array(values), TypeDesc::Array(element))
        | (PropertyValue::Array(values), TypeDesc::FixedArray(element, _)) => json!(
            values
                .iter()
                .map(|value| to_json_typed(value, element, entities))
                .collect::<Vec<_>>()
        ),
        (PropertyValue::Struct(values), TypeDesc::Struct(desc)) => {
            let mut object = Map::new();
            for (name, value) in values {
                let field = desc.fields.iter().find(|field| field.name == *name);
                object.insert(
                    name.clone(),
                    match field {
                        Some(field) => to_json_typed(value, &field.ty, entities),
                        None => to_json(value, entities),
                    },
                );
            }
            Value::Object(object)
        }
        _ => to_json(value, entities),
    }
}

/// A scene or graph literal as JSON: the untyped form a pin value, a variable's default or
/// a node setting is written in.
pub fn literal_json(literal: &PropertyLiteral) -> Value {
    match literal {
        PropertyLiteral::Bool(value) => json!(value),
        PropertyLiteral::Number(value) => json!(value),
        PropertyLiteral::Text(value) => json!(value),
        PropertyLiteral::Vector(values) => json!(values),
        PropertyLiteral::List(values) => {
            json!(values.iter().map(literal_json).collect::<Vec<_>>())
        }
        PropertyLiteral::Map(entries) => {
            let mut object = Map::new();
            for (key, value) in entries {
                object.insert(key.clone(), literal_json(value));
            }
            Value::Object(object)
        }
    }
}

/// The other way. An array of numbers becomes a vector, which is how a `Vec3` pin is
/// written; anything else becomes a list.
pub fn literal_from_json(value: &Value) -> Result<PropertyLiteral, ToolError> {
    Ok(match value {
        Value::Bool(value) => PropertyLiteral::Bool(*value),
        Value::Number(number) => {
            PropertyLiteral::Number(number.as_f64().ok_or_else(|| {
                ToolError::new(format!("`{number}` is not a number a graph holds"))
            })?)
        }
        Value::String(text) => PropertyLiteral::Text(text.clone()),
        Value::Array(values) => {
            let numbers: Option<Vec<f64>> = values.iter().map(Value::as_f64).collect();
            match numbers {
                Some(numbers) if !numbers.is_empty() => PropertyLiteral::Vector(numbers),
                _ => PropertyLiteral::List(
                    values
                        .iter()
                        .map(literal_from_json)
                        .collect::<Result<_, _>>()?,
                ),
            }
        }
        Value::Object(entries) => PropertyLiteral::Map(
            entries
                .iter()
                .map(|(key, value)| Ok((key.clone(), literal_from_json(value)?)))
                .collect::<Result<_, ToolError>>()?,
        ),
        Value::Null => return Err(ToolError::new("a value cannot be null")),
    })
}

/// Reads a value of `ty` from JSON, naming what was wrong with it.
pub fn from_json(
    ty: &TypeDesc,
    value: &Value,
    entities: &dyn Entities,
) -> Result<PropertyValue, ToolError> {
    from_json_at("value", ty, value, entities)
}

fn from_json_at(
    at: &str,
    ty: &TypeDesc,
    value: &Value,
    entities: &dyn Entities,
) -> Result<PropertyValue, ToolError> {
    let wrong = |wanted: &str| {
        Err(ToolError::new(format!(
            "`{at}` must be {wanted} for a `{}`, not {value}",
            type_name(ty)
        )))
    };
    let float = |value: &Value| value.as_f64();
    let numbers = |count: usize| -> Result<Vec<f32>, ToolError> {
        let Some(values) = value.as_array() else {
            return Err(ToolError::new(format!(
                "`{at}` must be an array of {count} numbers for a `{}`",
                type_name(ty)
            )));
        };
        // A colour may leave out its alpha.
        let allowed = *ty == TypeDesc::Color && values.len() == 3;
        if values.len() != count && !allowed {
            return Err(ToolError::new(format!(
                "`{at}` needs {count} numbers, not {}",
                values.len()
            )));
        }
        let mut out: Vec<f32> = Vec::with_capacity(count);
        for (index, value) in values.iter().enumerate() {
            match float(value) {
                Some(number) => out.push(number as f32),
                None => {
                    return Err(ToolError::new(format!("`{at}[{index}]` is not a number")));
                }
            }
        }
        if allowed {
            out.push(1.0);
        }
        Ok(out)
    };
    let fixed = |count: usize| -> Result<Vec<f32>, ToolError> { numbers(count) };

    Ok(match ty {
        TypeDesc::Bool => match value.as_bool() {
            Some(value) => PropertyValue::Bool(value),
            None => return wrong("a boolean"),
        },
        TypeDesc::I32 => match value.as_i64().and_then(|v| i32::try_from(v).ok()) {
            Some(value) => PropertyValue::I32(value),
            None => return wrong("a 32-bit integer"),
        },
        TypeDesc::I64 => match value.as_i64() {
            Some(value) => PropertyValue::I64(value),
            None => return wrong("an integer"),
        },
        TypeDesc::U32 => match value.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(value) => PropertyValue::U32(value),
            None => return wrong("an unsigned 32-bit integer"),
        },
        TypeDesc::U64 => match value.as_u64() {
            Some(value) => PropertyValue::U64(value),
            None => return wrong("an unsigned integer"),
        },
        TypeDesc::F32 => match float(value) {
            Some(value) => PropertyValue::F32(value as f32),
            None => return wrong("a number"),
        },
        TypeDesc::F64 => match float(value) {
            Some(value) => PropertyValue::F64(value),
            None => return wrong("a number"),
        },
        TypeDesc::Vec2 => PropertyValue::Vec2(array(fixed(2)?)),
        TypeDesc::Vec3 => PropertyValue::Vec3(array(fixed(3)?)),
        TypeDesc::Vec4 => PropertyValue::Vec4(array(fixed(4)?)),
        TypeDesc::Quat => PropertyValue::Quat(array(fixed(4)?)),
        TypeDesc::Color => PropertyValue::Color(array(fixed(4)?)),
        TypeDesc::Mat4 => PropertyValue::Mat4(array(fixed(16)?)),
        TypeDesc::String => match value.as_str() {
            Some(value) => PropertyValue::String(value.into()),
            None => return wrong("a string"),
        },
        TypeDesc::Asset => match value.as_str() {
            Some(value) => PropertyValue::Asset(value.into()),
            None => return wrong("a string naming an asset"),
        },
        TypeDesc::Entity => {
            let Some(id) = value.as_u64() else {
                return wrong("the scene id of an entity");
            };
            match entities.bits_of(id) {
                Some(bits) => PropertyValue::Entity(bits),
                None => {
                    return Err(ToolError::new(format!(
                        "`{at}`: no entity in this scene has the id {id}"
                    )));
                }
            }
        }
        TypeDesc::Enum(desc) => {
            let number = match value {
                Value::String(name) => desc.value_of(name).ok_or_else(|| {
                    let names: Vec<&str> =
                        desc.values.iter().map(|(name, _)| name.as_str()).collect();
                    ToolError::new(format!(
                        "`{at}`: `{}` has no value `{name}`; it takes {}",
                        desc.name,
                        names.join(", ")
                    ))
                })?,
                other => match other.as_i64().and_then(|v| i32::try_from(v).ok()) {
                    Some(number) => number,
                    None => return wrong("the name of one of the enum's values"),
                },
            };
            PropertyValue::Enum(number)
        }
        TypeDesc::Array(element) => {
            let Some(values) = value.as_array() else {
                return wrong("an array");
            };
            PropertyValue::Array(read_all(at, element, values, entities)?)
        }
        TypeDesc::FixedArray(element, count) => {
            let Some(values) = value.as_array() else {
                return wrong("an array");
            };
            if values.len() != *count {
                return Err(ToolError::new(format!(
                    "`{at}` needs exactly {count} elements, not {}",
                    values.len()
                )));
            }
            PropertyValue::Array(read_all(at, element, values, entities)?)
        }
        TypeDesc::Struct(desc) => {
            let Some(object) = value.as_object() else {
                return wrong("an object");
            };
            for name in object.keys() {
                if !desc.fields.iter().any(|field| field.name == *name) {
                    return Err(ToolError::new(format!(
                        "`{}` has no field `{name}`",
                        desc.name
                    )));
                }
            }
            let mut fields = Vec::with_capacity(desc.fields.len());
            for field in &desc.fields {
                let Some(value) = object.get(&field.name) else {
                    return Err(ToolError::new(format!(
                        "`{at}.{}` is missing; a struct is written whole",
                        field.name
                    )));
                };
                fields.push((
                    field.name.clone(),
                    from_json_at(&format!("{at}.{}", field.name), &field.ty, value, entities)?,
                ));
            }
            PropertyValue::Struct(fields)
        }
    })
}

fn read_all(
    at: &str,
    element: &TypeDesc,
    values: &[Value],
    entities: &dyn Entities,
) -> Result<Vec<PropertyValue>, ToolError> {
    values
        .iter()
        .enumerate()
        .map(|(index, value)| from_json_at(&format!("{at}[{index}]"), element, value, entities))
        .collect()
}

/// A vector of the right length as a fixed array; the caller has already checked the count.
fn array<const N: usize>(values: Vec<f32>) -> [f32; N] {
    let mut out = [0.0; N];
    out[..values.len().min(N)].copy_from_slice(&values[..values.len().min(N)]);
    out
}
