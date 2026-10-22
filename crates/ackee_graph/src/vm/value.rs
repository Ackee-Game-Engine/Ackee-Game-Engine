//! The values registers hold.

use std::fmt;
use std::sync::Arc;

use ackee_reflect::{PropertyValue, TypeDesc};

/// A value in the VM. Small values are held inline; text, arrays, structs and matrices are
/// shared, so copying a value between registers never copies their contents.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Bool(bool),
    I32(i32),
    I64(i64),
    U32(u32),
    U64(u64),
    F32(f32),
    F64(f64),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Quat([f32; 4]),
    Color([f32; 4]),
    Mat4(Arc<[f32; 16]>),
    String(Arc<str>),
    /// Entity bits: generation in the high 32 bits, index in the low 32; 0 for none.
    Entity(u64),
    Asset(Arc<str>),
    Enum(i32),
    Array(Arc<Vec<Value>>),
    Struct(Arc<Vec<(String, Value)>>),
    /// A handle into the host's per-tick pose arena; 0 is the rest pose. An animation graph
    /// builds an expression tree of these, so the VM never touches joint data and the engine
    /// evaluates only what the output pose reaches.
    Pose(u32),
}

impl Default for Value {
    fn default() -> Self {
        Self::Bool(false)
    }
}

impl Value {
    /// The type's zero value (as [`PropertyValue::default_for`]).
    pub fn default_for(ty: &TypeDesc) -> Self {
        Self::from(&PropertyValue::default_for(ty))
    }

    /// What a register or function output of this slot starts at: the rest pose for a pose,
    /// the type's zero value otherwise.
    pub fn default_for_slot(slot: &crate::compile::SlotType) -> Self {
        match slot {
            crate::compile::SlotType::Pose => Self::Pose(0),
            crate::compile::SlotType::Value(ty) => Self::default_for(ty),
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::I32(v) | Self::Enum(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::U64(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Self::F32(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) | Self::Asset(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_pose(&self) -> Option<u32> {
        match self {
            Self::Pose(handle) => Some(*handle),
            _ => None,
        }
    }

    /// The name of the value's kind, for errors.
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Pose(_) => crate::types::POSE,
            other => PropertyValue::from(other).kind().name(),
        }
    }
}

impl From<&PropertyValue> for Value {
    fn from(value: &PropertyValue) -> Self {
        match value {
            PropertyValue::Bool(v) => Self::Bool(*v),
            PropertyValue::I32(v) => Self::I32(*v),
            PropertyValue::I64(v) => Self::I64(*v),
            PropertyValue::U32(v) => Self::U32(*v),
            PropertyValue::U64(v) => Self::U64(*v),
            PropertyValue::F32(v) => Self::F32(*v),
            PropertyValue::F64(v) => Self::F64(*v),
            PropertyValue::Vec2(v) => Self::Vec2(*v),
            PropertyValue::Vec3(v) => Self::Vec3(*v),
            PropertyValue::Vec4(v) => Self::Vec4(*v),
            PropertyValue::Quat(v) => Self::Quat(*v),
            PropertyValue::Color(v) => Self::Color(*v),
            PropertyValue::Mat4(v) => Self::Mat4(Arc::new(*v)),
            PropertyValue::String(s) => Self::String(s.as_str().into()),
            PropertyValue::Entity(v) => Self::Entity(*v),
            PropertyValue::Asset(s) => Self::Asset(s.as_str().into()),
            PropertyValue::Enum(v) => Self::Enum(*v),
            PropertyValue::Array(items) => {
                Self::Array(Arc::new(items.iter().map(Self::from).collect()))
            }
            PropertyValue::Struct(fields) => Self::Struct(Arc::new(
                fields
                    .iter()
                    .map(|(n, v)| (n.clone(), Self::from(v)))
                    .collect(),
            )),
        }
    }
}

impl From<PropertyValue> for Value {
    fn from(value: PropertyValue) -> Self {
        Self::from(&value)
    }
}

impl From<&Value> for PropertyValue {
    fn from(value: &Value) -> Self {
        match value {
            Value::Bool(v) => Self::Bool(*v),
            Value::I32(v) => Self::I32(*v),
            Value::I64(v) => Self::I64(*v),
            Value::U32(v) => Self::U32(*v),
            Value::U64(v) => Self::U64(*v),
            Value::F32(v) => Self::F32(*v),
            Value::F64(v) => Self::F64(*v),
            Value::Vec2(v) => Self::Vec2(*v),
            Value::Vec3(v) => Self::Vec3(*v),
            Value::Vec4(v) => Self::Vec4(*v),
            Value::Quat(v) => Self::Quat(*v),
            Value::Color(v) => Self::Color(*v),
            Value::Mat4(v) => Self::Mat4(**v),
            Value::String(s) => Self::String(s.to_string()),
            Value::Entity(v) => Self::Entity(*v),
            Value::Asset(s) => Self::Asset(s.to_string()),
            Value::Enum(v) => Self::Enum(*v),
            Value::Array(items) => Self::Array(items.iter().map(Self::from).collect()),
            Value::Struct(fields) => Self::Struct(
                fields
                    .iter()
                    .map(|(n, v)| (n.clone(), Self::from(v)))
                    .collect(),
            ),
            // A pose has no reflected type; its handle is what an inspector can show.
            Value::Pose(handle) => Self::U32(*handle),
        }
    }
}

impl From<Value> for PropertyValue {
    fn from(value: Value) -> Self {
        Self::from(&value)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Text shows as itself, not quoted.
            Self::String(s) | Self::Asset(s) => f.write_str(s),
            Self::Pose(0) => f.write_str("rest pose"),
            Self::Pose(handle) => write!(f, "pose {handle}"),
            // Written here rather than through a reflected value, so the items inside show
            // the way they do on their own (and a pose shows as a pose, having no type).
            Self::Array(items) => {
                f.write_str("[")?;
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    item.fmt(f)?;
                }
                f.write_str("]")
            }
            other => PropertyValue::from(other).fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_convert_both_ways() {
        for value in [
            PropertyValue::Bool(true),
            PropertyValue::U64(7),
            PropertyValue::Vec3([1.0, 2.0, 3.0]),
            PropertyValue::Mat4([2.0; 16]),
            PropertyValue::String("hi".into()),
            PropertyValue::Asset("a.png".into()),
            PropertyValue::Entity(5),
            PropertyValue::Enum(2),
            PropertyValue::Array(vec![PropertyValue::I32(1), PropertyValue::I32(2)]),
            PropertyValue::Struct(vec![("x".into(), PropertyValue::F64(0.5))]),
        ] {
            assert_eq!(PropertyValue::from(Value::from(&value)), value);
        }
        assert_eq!(
            Value::default_for(&TypeDesc::Quat),
            Value::Quat([0.0, 0.0, 0.0, 1.0])
        );
        assert_eq!(Value::String("a b".into()).to_string(), "a b");
        assert_eq!(Value::Vec2([1.0, 2.5]).to_string(), "(1, 2.5)");
        assert_eq!(Value::Enum(3).as_i32(), Some(3));
        assert_eq!(Value::F32(1.0).kind_name(), "f32");
        assert_eq!(Value::Pose(7).kind_name(), "pose");
        assert_eq!(Value::Pose(7).as_pose(), Some(7));
        assert_eq!(Value::Pose(0).to_string(), "rest pose");
        assert_eq!(Value::Pose(7).to_string(), "pose 7");
        assert_eq!(PropertyValue::from(&Value::Pose(7)), PropertyValue::U32(7));
        // Values stay small: a register is three machine words.
        assert!(size_of::<Value>() <= 24, "{}", size_of::<Value>());
    }
}
