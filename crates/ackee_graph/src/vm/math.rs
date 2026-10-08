//! Math, logic, text and conversion operations.
//!
//! Vector, rotation and matrix operations are glam's, so a graph computes the same floats as
//! native Rust gameplay code (and C++ code following the SDK's math-parity rules). Integer
//! arithmetic wraps; division and remainder by zero are errors. Nothing here panics.

use std::sync::Arc;

use ackee_reflect::PropertyType;
use glam::{FloatExt, Mat4, Quat, Vec2, Vec3, Vec4};

use super::value::Value;
use crate::registry::MathFn;

pub(super) fn wrong(func: MathFn, args: &[Value]) -> String {
    let kinds: Vec<&str> = args.iter().map(Value::kind_name).collect();
    format!("`{func:?}` can't take ({})", kinds.join(", "))
}

fn clamp<T: PartialOrd>(v: T, min: T, max: T) -> T {
    if v < min {
        min
    } else if v > max {
        max
    } else {
        v
    }
}

fn quat(v: [f32; 4]) -> Quat {
    Quat::from_array(v)
}

fn mat(v: &[f32; 16]) -> Mat4 {
    Mat4::from_cols_array(v)
}

fn mat_value(m: Mat4) -> Value {
    Value::Mat4(Arc::new(m.to_cols_array()))
}

macro_rules! int_ops {
    ($func:expr, $args:expr, $($variant:ident),*) => {
        match ($func, $args) {
            $(
                (MathFn::Add, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a.wrapping_add(*b))),
                (MathFn::Subtract, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a.wrapping_sub(*b))),
                (MathFn::Multiply, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a.wrapping_mul(*b))),
                (MathFn::Divide, [Value::$variant(a), Value::$variant(b)]) => {
                    return if *b == 0 {
                        Err("division by zero".into())
                    } else {
                        Ok(Value::$variant(a.wrapping_div(*b)))
                    };
                }
                (MathFn::Modulo, [Value::$variant(a), Value::$variant(b)]) => {
                    return if *b == 0 {
                        Err("remainder of division by zero".into())
                    } else {
                        Ok(Value::$variant(a.wrapping_rem(*b)))
                    };
                }
                (MathFn::Min, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(*a.min(b))),
                (MathFn::Max, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(*a.max(b))),
                (MathFn::Clamp, [Value::$variant(v), Value::$variant(lo), Value::$variant(hi)]) => return Ok(Value::$variant(clamp(*v, *lo, *hi))),
                (MathFn::Less, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a < b)),
                (MathFn::LessEqual, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a <= b)),
                (MathFn::Greater, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a > b)),
                (MathFn::GreaterEqual, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a >= b)),
            )*
            _ => {}
        }
    };
}

macro_rules! signed_ops {
    ($func:expr, $args:expr, $($variant:ident),*) => {
        match ($func, $args) {
            $(
                (MathFn::Abs, [Value::$variant(v)]) => return Ok(Value::$variant(v.wrapping_abs())),
                (MathFn::Negate, [Value::$variant(v)]) => return Ok(Value::$variant(v.wrapping_neg())),
            )*
            _ => {}
        }
    };
}

macro_rules! float_ops {
    ($func:expr, $args:expr, $($variant:ident),*) => {
        match ($func, $args) {
            $(
                (MathFn::Add, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a + b)),
                (MathFn::Subtract, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a - b)),
                (MathFn::Multiply, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a * b)),
                (MathFn::Divide, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a / b)),
                (MathFn::Modulo, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a % b)),
                (MathFn::Min, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a.min(*b))),
                (MathFn::Max, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(a.max(*b))),
                (MathFn::Clamp, [Value::$variant(v), Value::$variant(lo), Value::$variant(hi)]) => return Ok(Value::$variant(clamp(*v, *lo, *hi))),
                (MathFn::Less, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a < b)),
                (MathFn::LessEqual, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a <= b)),
                (MathFn::Greater, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a > b)),
                (MathFn::GreaterEqual, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::Bool(a >= b)),
                (MathFn::Abs, [Value::$variant(v)]) => return Ok(Value::$variant(v.abs())),
                (MathFn::Negate, [Value::$variant(v)]) => return Ok(Value::$variant(-v)),
                (MathFn::Sin, [Value::$variant(v)]) => return Ok(Value::$variant(v.sin())),
                (MathFn::Cos, [Value::$variant(v)]) => return Ok(Value::$variant(v.cos())),
                (MathFn::Tan, [Value::$variant(v)]) => return Ok(Value::$variant(v.tan())),
                (MathFn::Asin, [Value::$variant(v)]) => return Ok(Value::$variant(v.asin())),
                (MathFn::Acos, [Value::$variant(v)]) => return Ok(Value::$variant(v.acos())),
                (MathFn::Atan, [Value::$variant(v)]) => return Ok(Value::$variant(v.atan())),
                (MathFn::Sqrt, [Value::$variant(v)]) => return Ok(Value::$variant(v.sqrt())),
                (MathFn::Exp, [Value::$variant(v)]) => return Ok(Value::$variant(v.exp())),
                (MathFn::Ln, [Value::$variant(v)]) => return Ok(Value::$variant(v.ln())),
                (MathFn::Floor, [Value::$variant(v)]) => return Ok(Value::$variant(v.floor())),
                (MathFn::Ceil, [Value::$variant(v)]) => return Ok(Value::$variant(v.ceil())),
                (MathFn::Round, [Value::$variant(v)]) => return Ok(Value::$variant(v.round())),
                (MathFn::ToRadians, [Value::$variant(v)]) => return Ok(Value::$variant(v.to_radians())),
                (MathFn::ToDegrees, [Value::$variant(v)]) => return Ok(Value::$variant(v.to_degrees())),
                (MathFn::Atan2, [Value::$variant(y), Value::$variant(x)]) => return Ok(Value::$variant(y.atan2(*x))),
                (MathFn::Pow, [Value::$variant(b), Value::$variant(e)]) => return Ok(Value::$variant(b.powf(*e))),
                (MathFn::Lerp, [Value::$variant(a), Value::$variant(b), Value::$variant(t)]) => return Ok(Value::$variant(a.lerp(*b, *t))),
            )*
            _ => {}
        }
    };
}

macro_rules! vector_ops {
    ($func:expr, $args:expr, $($variant:ident => $glam:ident),*) => {
        match ($func, $args) {
            $(
                (MathFn::Add, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(($glam::from_array(*a) + $glam::from_array(*b)).to_array())),
                (MathFn::Subtract, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(($glam::from_array(*a) - $glam::from_array(*b)).to_array())),
                (MathFn::Multiply, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(($glam::from_array(*a) * $glam::from_array(*b)).to_array())),
                (MathFn::Divide, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant(($glam::from_array(*a) / $glam::from_array(*b)).to_array())),
                (MathFn::Min, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant($glam::from_array(*a).min($glam::from_array(*b)).to_array())),
                (MathFn::Max, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::$variant($glam::from_array(*a).max($glam::from_array(*b)).to_array())),
                (MathFn::Scale, [Value::$variant(v), Value::F32(s)]) => return Ok(Value::$variant(($glam::from_array(*v) * *s).to_array())),
                (MathFn::Negate, [Value::$variant(v)]) => return Ok(Value::$variant((-$glam::from_array(*v)).to_array())),
                (MathFn::Normalize, [Value::$variant(v)]) => return Ok(Value::$variant($glam::from_array(*v).normalize_or_zero().to_array())),
                (MathFn::Dot, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::F32($glam::from_array(*a).dot($glam::from_array(*b)))),
                (MathFn::Distance, [Value::$variant(a), Value::$variant(b)]) => return Ok(Value::F32($glam::from_array(*a).distance($glam::from_array(*b)))),
                (MathFn::Length, [Value::$variant(v)]) => return Ok(Value::F32($glam::from_array(*v).length())),
                (MathFn::LengthSquared, [Value::$variant(v)]) => return Ok(Value::F32($glam::from_array(*v).length_squared())),
                (MathFn::Lerp, [Value::$variant(a), Value::$variant(b), Value::F32(t)]) => return Ok(Value::$variant($glam::from_array(*a).lerp($glam::from_array(*b), *t).to_array())),
            )*
            _ => {}
        }
    };
}

macro_rules! int_binary {
    ($func:expr, $variant:ident, $a:expr, $b:expr) => {
        match $func {
            MathFn::Add => Some(Ok(Value::$variant($a.wrapping_add($b)))),
            MathFn::Subtract => Some(Ok(Value::$variant($a.wrapping_sub($b)))),
            MathFn::Multiply => Some(Ok(Value::$variant($a.wrapping_mul($b)))),
            MathFn::Divide if $b == 0 => Some(Err("division by zero".into())),
            MathFn::Divide => Some(Ok(Value::$variant($a.wrapping_div($b)))),
            MathFn::Modulo if $b == 0 => Some(Err("remainder of division by zero".into())),
            MathFn::Modulo => Some(Ok(Value::$variant($a.wrapping_rem($b)))),
            MathFn::Min => Some(Ok(Value::$variant($a.min($b)))),
            MathFn::Max => Some(Ok(Value::$variant($a.max($b)))),
            MathFn::Equal => Some(Ok(Value::Bool($a == $b))),
            MathFn::NotEqual => Some(Ok(Value::Bool($a != $b))),
            MathFn::Less => Some(Ok(Value::Bool($a < $b))),
            MathFn::LessEqual => Some(Ok(Value::Bool($a <= $b))),
            MathFn::Greater => Some(Ok(Value::Bool($a > $b))),
            MathFn::GreaterEqual => Some(Ok(Value::Bool($a >= $b))),
            _ => None,
        }
    };
}

macro_rules! float_binary {
    ($func:expr, $variant:ident, $a:expr, $b:expr) => {
        match $func {
            MathFn::Add => Some(Ok(Value::$variant($a + $b))),
            MathFn::Subtract => Some(Ok(Value::$variant($a - $b))),
            MathFn::Multiply => Some(Ok(Value::$variant($a * $b))),
            MathFn::Divide => Some(Ok(Value::$variant($a / $b))),
            MathFn::Modulo => Some(Ok(Value::$variant($a % $b))),
            MathFn::Min => Some(Ok(Value::$variant($a.min($b)))),
            MathFn::Max => Some(Ok(Value::$variant($a.max($b)))),
            MathFn::Equal => Some(Ok(Value::Bool($a == $b))),
            MathFn::NotEqual => Some(Ok(Value::Bool($a != $b))),
            MathFn::Less => Some(Ok(Value::Bool($a < $b))),
            MathFn::LessEqual => Some(Ok(Value::Bool($a <= $b))),
            MathFn::Greater => Some(Ok(Value::Bool($a > $b))),
            MathFn::GreaterEqual => Some(Ok(Value::Bool($a >= $b))),
            _ => None,
        }
    };
}

/// Two-operand arithmetic and comparisons on numbers, dispatched on the operands' kinds
/// first: the common case of every graph. `None` for anything else.
#[inline]
pub(super) fn binary(func: MathFn, a: &Value, b: &Value) -> Option<Result<Value, String>> {
    match (a, b) {
        (Value::F32(a), Value::F32(b)) => float_binary!(func, F32, *a, *b),
        (Value::I32(a), Value::I32(b)) => int_binary!(func, I32, *a, *b),
        (Value::F64(a), Value::F64(b)) => float_binary!(func, F64, *a, *b),
        (Value::I64(a), Value::I64(b)) => int_binary!(func, I64, *a, *b),
        (Value::U32(a), Value::U32(b)) => int_binary!(func, U32, *a, *b),
        (Value::U64(a), Value::U64(b)) => int_binary!(func, U64, *a, *b),
        (Value::Bool(a), Value::Bool(b)) => match func {
            MathFn::And => Some(Ok(Value::Bool(*a && *b))),
            MathFn::Or => Some(Ok(Value::Bool(*a || *b))),
            MathFn::Xor | MathFn::NotEqual => Some(Ok(Value::Bool(a != b))),
            MathFn::Equal => Some(Ok(Value::Bool(a == b))),
            _ => None,
        },
        _ => None,
    }
}

/// A single-output operation.
pub(super) fn math(func: MathFn, kind: PropertyType, args: &[Value]) -> Result<Value, String> {
    if let Some(result) = super::arrays::array_op(func, args) {
        return result;
    }
    if let Some(result) = super::mathf::gameplay(func, args) {
        return result;
    }
    if let Some(result) = super::strings::text_op(func, args) {
        return result;
    }
    if let Some(result) = super::collections::collection_op(func, args) {
        return result;
    }
    if let [a, b] = args
        && let Some(result) = binary(func, a, b)
    {
        return result;
    }
    int_ops!(func, args, I32, I64, U32, U64);
    signed_ops!(func, args, I32, I64);
    float_ops!(func, args, F32, F64);
    vector_ops!(func, args, Vec2 => Vec2, Vec3 => Vec3, Vec4 => Vec4, Color => Vec4);
    Ok(match (func, args) {
        (MathFn::Equal, [a, b]) => Value::Bool(a == b),
        (MathFn::NotEqual, [a, b]) => Value::Bool(a != b),
        (MathFn::Ease, [Value::F32(t), Value::Enum(curve) | Value::I32(curve)]) => {
            Value::F32(ackee_core::ease::ease(i64::from(*curve), *t))
        }
        (MathFn::Cross, [Value::Vec3(a), Value::Vec3(b)]) => {
            Value::Vec3(Vec3::from_array(*a).cross(Vec3::from_array(*b)).to_array())
        }
        (MathFn::Make, parts) => {
            let f: Vec<f32> = parts
                .iter()
                .map(|p| p.as_f32().ok_or_else(|| wrong(func, args)))
                .collect::<Result<_, _>>()?;
            match (kind, f.as_slice()) {
                (PropertyType::Vec2, [x, y]) => Value::Vec2([*x, *y]),
                (PropertyType::Vec3, [x, y, z]) => Value::Vec3([*x, *y, *z]),
                (PropertyType::Vec4, [x, y, z, w]) => Value::Vec4([*x, *y, *z, *w]),
                (PropertyType::Color, [r, g, b, a]) => Value::Color([*r, *g, *b, *a]),
                (PropertyType::Quat, [x, y, z, w]) => Value::Quat([*x, *y, *z, *w]),
                _ => return Err(wrong(func, args)),
            }
        }
        (MathFn::Multiply, [Value::Quat(a), Value::Quat(b)]) => {
            Value::Quat((quat(*a) * quat(*b)).to_array())
        }
        (MathFn::Inverse, [Value::Quat(q)]) => Value::Quat(quat(*q).inverse().to_array()),
        (MathFn::Normalize, [Value::Quat(q)]) => {
            let q = quat(*q);
            Value::Quat(if q.length_squared() > 0.0 {
                q.normalize().to_array()
            } else {
                Quat::IDENTITY.to_array()
            })
        }
        (MathFn::Identity, []) if kind == PropertyType::Quat => {
            Value::Quat(Quat::IDENTITY.to_array())
        }
        (MathFn::Identity, []) => mat_value(Mat4::IDENTITY),
        (MathFn::Slerp, [Value::Quat(a), Value::Quat(b), Value::F32(t)]) => {
            Value::Quat(quat(*a).slerp(quat(*b), *t).to_array())
        }
        (MathFn::Rotate, [Value::Quat(q), Value::Vec3(v)]) => {
            Value::Vec3((quat(*q) * Vec3::from_array(*v)).to_array())
        }
        (MathFn::RotationX, [Value::F32(angle)]) => {
            Value::Quat(Quat::from_rotation_x(*angle).to_array())
        }
        (MathFn::RotationY, [Value::F32(angle)]) => {
            Value::Quat(Quat::from_rotation_y(*angle).to_array())
        }
        (MathFn::RotationZ, [Value::F32(angle)]) => {
            Value::Quat(Quat::from_rotation_z(*angle).to_array())
        }
        (MathFn::LookAt, [Value::Vec3(eye), Value::Vec3(target), Value::Vec3(up)]) => {
            // The SDKs' `Transform::looking_to`, operation for operation.
            let forward =
                (Vec3::from_array(*target) - Vec3::from_array(*eye)).normalize_or(Vec3::NEG_Z);
            let right = Vec3::from_array(*up).cross(-forward).normalize_or(Vec3::X);
            let up = (-forward).cross(right);
            Value::Quat(Quat::from_mat3(&glam::Mat3::from_cols(right, up, -forward)).to_array())
        }
        (MathFn::FromAxisAngle, [Value::Vec3(axis), Value::F32(angle)]) => {
            let axis = Vec3::from_array(*axis).normalize_or_zero();
            Value::Quat(if axis == Vec3::ZERO {
                Quat::IDENTITY.to_array()
            } else {
                Quat::from_axis_angle(axis, *angle).to_array()
            })
        }
        (MathFn::Multiply, [Value::Mat4(a), Value::Mat4(b)]) => mat_value(mat(a) * mat(b)),
        (MathFn::Inverse, [Value::Mat4(m)]) => mat_value(mat(m).inverse()),
        (MathFn::TransformPoint, [Value::Mat4(m), Value::Vec3(p)]) => {
            Value::Vec3(mat(m).transform_point3(Vec3::from_array(*p)).to_array())
        }
        (MathFn::TransformVector, [Value::Mat4(m), Value::Vec3(v)]) => {
            Value::Vec3(mat(m).transform_vector3(Vec3::from_array(*v)).to_array())
        }
        (MathFn::Compose, [Value::Vec3(t), Value::Quat(r), Value::Vec3(s)]) => {
            mat_value(Mat4::from_scale_rotation_translation(
                Vec3::from_array(*s),
                quat(*r),
                Vec3::from_array(*t),
            ))
        }
        (MathFn::And, [Value::Bool(a), Value::Bool(b)]) => Value::Bool(*a && *b),
        (MathFn::Or, [Value::Bool(a), Value::Bool(b)]) => Value::Bool(*a || *b),
        (MathFn::Xor, [Value::Bool(a), Value::Bool(b)]) => Value::Bool(a != b),
        (MathFn::Not, [Value::Bool(v)]) => Value::Bool(!v),
        (MathFn::Append, [Value::String(a), Value::String(b)]) => {
            Value::String(format!("{a}{b}").into())
        }
        (MathFn::StringLength, [Value::String(s)]) => {
            Value::I32(i32::try_from(s.chars().count()).unwrap_or(i32::MAX))
        }
        (MathFn::Contains, [Value::String(text), Value::String(part)]) => {
            Value::Bool(text.contains(&**part))
        }
        (MathFn::ToString, [value]) => Value::String(value.to_string().into()),
        (MathFn::IsValid, [Value::Entity(bits)]) => Value::Bool(*bits != 0),
        _ => return Err(wrong(func, args)),
    })
}

/// The components of a vector, color or rotation (`Break`), and how many there are.
pub(super) fn break_value(value: &Value) -> Result<([f32; 4], usize), String> {
    Ok(match value {
        Value::Vec2([x, y]) => ([*x, *y, 0.0, 0.0], 2),
        Value::Vec3([x, y, z]) => ([*x, *y, *z, 0.0], 3),
        Value::Vec4(v) | Value::Color(v) | Value::Quat(v) => (*v, 4),
        other => return Err(format!("`Break` can't take a {}", other.kind_name())),
    })
}

/// A value converted between number kinds (Rust `as` semantics: floats saturate into
/// integers, NaN becomes 0), an enum to its `i32`, or an asset path to text.
pub(super) fn convert(to: PropertyType, value: &Value) -> Result<Value, String> {
    macro_rules! number {
        ($v:expr) => {
            match to {
                PropertyType::I32 => Value::I32($v as i32),
                PropertyType::I64 => Value::I64($v as i64),
                PropertyType::U32 => Value::U32($v as u32),
                PropertyType::U64 => Value::U64($v as u64),
                PropertyType::F32 => Value::F32($v as f32),
                PropertyType::F64 => Value::F64($v as f64),
                _ => return Err(format!("can't convert a number to {to}")),
            }
        };
    }
    Ok(match value {
        Value::I32(v) => number!(*v),
        Value::I64(v) => number!(*v),
        Value::U32(v) => number!(*v),
        Value::U64(v) => number!(*v),
        Value::F32(v) => number!(*v),
        Value::F64(v) => number!(*v),
        Value::Enum(v) if to == PropertyType::I32 => Value::I32(*v),
        Value::Bool(v) if to == PropertyType::I32 => Value::I32(i32::from(*v)),
        Value::Asset(s) if to == PropertyType::String => Value::String(s.clone()),
        other => return Err(format!("can't convert a {} to {to}", other.kind_name())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(func: MathFn, kind: PropertyType, args: &[Value]) -> Value {
        math(func, kind, args).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn scalar_math_wraps_and_refuses_division_by_zero() {
        use MathFn::*;
        let k = PropertyType::I32;
        assert_eq!(
            run(Add, k, &[Value::I32(i32::MAX), Value::I32(1)]),
            Value::I32(i32::MIN)
        );
        assert_eq!(
            run(Negate, k, &[Value::I32(i32::MIN)]),
            Value::I32(i32::MIN)
        );
        assert_eq!(
            run(Modulo, k, &[Value::I32(-7), Value::I32(3)]),
            Value::I32(-1)
        );
        assert_eq!(
            run(Divide, k, &[Value::I32(i32::MIN), Value::I32(-1)]),
            Value::I32(i32::MIN)
        );
        assert!(math(Divide, k, &[Value::I32(1), Value::I32(0)]).is_err());
        assert!(math(Modulo, PropertyType::U64, &[Value::U64(1), Value::U64(0)]).is_err());
        // A reversed range doesn't panic.
        assert_eq!(
            run(Clamp, k, &[Value::I32(5), Value::I32(10), Value::I32(0)]),
            Value::I32(10)
        );
        assert_eq!(
            run(Less, k, &[Value::I32(1), Value::I32(2)]),
            Value::Bool(true)
        );
        let f = PropertyType::F32;
        assert_eq!(
            run(Divide, f, &[Value::F32(1.0), Value::F32(0.0)]),
            Value::F32(f32::INFINITY)
        );
        assert_eq!(
            run(
                Lerp,
                f,
                &[Value::F32(2.0), Value::F32(4.0), Value::F32(0.25)]
            ),
            Value::F32(2.5)
        );
        assert_eq!(
            run(
                Atan2,
                PropertyType::F64,
                &[Value::F64(1.0), Value::F64(1.0)]
            ),
            Value::F64(std::f64::consts::FRAC_PI_4)
        );
        assert_eq!(
            run(Pow, f, &[Value::F32(2.0), Value::F32(10.0)]),
            Value::F32(1024.0)
        );
        assert!(math(Add, k, &[Value::I32(1), Value::F32(1.0)]).is_err());
        // The fast path agrees with the general one.
        for func in [
            Add,
            Subtract,
            Multiply,
            Divide,
            Modulo,
            Min,
            Max,
            Less,
            GreaterEqual,
            Equal,
        ] {
            for (a, b) in [
                (Value::F32(7.5), Value::F32(-2.0)),
                (Value::I64(-9), Value::I64(4)),
                (Value::U32(3), Value::U32(8)),
            ] {
                assert_eq!(
                    binary(func, &a, &b).unwrap(),
                    math(func, k, &[a.clone(), b.clone()])
                );
            }
        }
    }

    #[test]
    fn vector_rotation_and_matrix_math_follow_glam() {
        use MathFn::*;
        let v3 = PropertyType::Vec3;
        let a = Vec3::new(1.0, 2.0, 3.0);
        let b = Vec3::new(-4.0, 0.5, 2.0);
        assert_eq!(
            run(
                Cross,
                v3,
                &[Value::Vec3(a.to_array()), Value::Vec3(b.to_array())]
            ),
            Value::Vec3(a.cross(b).to_array())
        );
        assert_eq!(
            run(
                Lerp,
                v3,
                &[
                    Value::Vec3(a.to_array()),
                    Value::Vec3(b.to_array()),
                    Value::F32(0.3)
                ]
            ),
            Value::Vec3(a.lerp(b, 0.3).to_array())
        );
        assert_eq!(
            run(Normalize, v3, &[Value::Vec3([0.0; 3])]),
            Value::Vec3([0.0; 3])
        );
        assert_eq!(
            run(Length, v3, &[Value::Vec3([3.0, 4.0, 0.0])]),
            Value::F32(5.0)
        );
        assert_eq!(
            run(
                Scale,
                PropertyType::Color,
                &[Value::Color([1.0, 0.5, 0.0, 1.0]), Value::F32(2.0)]
            ),
            Value::Color([2.0, 1.0, 0.0, 2.0])
        );
        assert_eq!(
            run(
                Make,
                v3,
                &[Value::F32(1.0), Value::F32(2.0), Value::F32(3.0)]
            ),
            Value::Vec3([1.0, 2.0, 3.0])
        );
        assert_eq!(
            break_value(&Value::Vec2([1.0, 2.0])).unwrap(),
            ([1.0, 2.0, 0.0, 0.0], 2)
        );

        let q = PropertyType::Quat;
        let turn = Quat::from_axis_angle(Vec3::Y, 1.2);
        let turned = run(
            FromAxisAngle,
            q,
            &[Value::Vec3([0.0, 2.0, 0.0]), Value::F32(1.2)],
        );
        assert_eq!(turned, Value::Quat(turn.to_array()));
        assert_eq!(
            run(Rotate, q, &[turned.clone(), Value::Vec3(a.to_array())]),
            Value::Vec3((turn * a).to_array())
        );
        assert_eq!(
            run(FromAxisAngle, q, &[Value::Vec3([0.0; 3]), Value::F32(1.0)]),
            Value::Quat(Quat::IDENTITY.to_array())
        );
        assert_eq!(
            run(Identity, q, &[]),
            Value::Quat(Quat::IDENTITY.to_array())
        );
        assert_eq!(
            run(
                Slerp,
                q,
                &[
                    Value::Quat(Quat::IDENTITY.to_array()),
                    turned,
                    Value::F32(0.5)
                ]
            ),
            Value::Quat(Quat::IDENTITY.slerp(turn, 0.5).to_array())
        );

        let m = PropertyType::Mat4;
        let composed = run(
            Compose,
            m,
            &[
                Value::Vec3([1.0, 2.0, 3.0]),
                Value::Quat(turn.to_array()),
                Value::Vec3([2.0; 3]),
            ],
        );
        let expected =
            Mat4::from_scale_rotation_translation(Vec3::splat(2.0), turn, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(composed, mat_value(expected));
        assert_eq!(
            run(TransformPoint, m, &[composed, Value::Vec3(b.to_array())]),
            Value::Vec3(expected.transform_point3(b).to_array())
        );
        assert_eq!(run(Identity, m, &[]), mat_value(Mat4::IDENTITY));
    }

    #[test]
    fn logic_text_entities_and_conversions() {
        use MathFn::*;
        let b = PropertyType::Bool;
        assert_eq!(
            run(Xor, b, &[Value::Bool(true), Value::Bool(true)]),
            Value::Bool(false)
        );
        assert_eq!(run(Not, b, &[Value::Bool(false)]), Value::Bool(true));
        let s = PropertyType::String;
        assert_eq!(
            run(
                Append,
                s,
                &[Value::String("ab".into()), Value::String("é".into())]
            ),
            Value::String("abé".into())
        );
        assert_eq!(
            run(StringLength, s, &[Value::String("abé".into())]),
            Value::I32(3)
        );
        assert_eq!(
            run(
                Contains,
                s,
                &[Value::String("hello".into()), Value::String("ell".into())]
            ),
            Value::Bool(true)
        );
        assert_eq!(
            run(
                ToString,
                PropertyType::Vec3,
                &[Value::Vec3([1.0, 0.5, 0.0])]
            ),
            Value::String("(1, 0.5, 0)".into())
        );
        assert_eq!(
            run(ToString, s, &[Value::String("x".into())]),
            Value::String("x".into())
        );
        assert_eq!(
            run(Equal, PropertyType::Enum, &[Value::Enum(1), Value::Enum(1)]),
            Value::Bool(true)
        );
        assert_eq!(
            run(IsValid, PropertyType::Entity, &[Value::Entity(0)]),
            Value::Bool(false)
        );

        assert_eq!(
            convert(PropertyType::F32, &Value::I32(3)).unwrap(),
            Value::F32(3.0)
        );
        assert_eq!(
            convert(PropertyType::I32, &Value::F32(1e20)).unwrap(),
            Value::I32(i32::MAX)
        );
        assert_eq!(
            convert(PropertyType::U32, &Value::F32(f32::NAN)).unwrap(),
            Value::U32(0)
        );
        assert_eq!(
            convert(PropertyType::I32, &Value::Enum(2)).unwrap(),
            Value::I32(2)
        );
        assert_eq!(
            convert(PropertyType::String, &Value::Asset("a.png".into())).unwrap(),
            Value::String("a.png".into())
        );
        assert_eq!(
            convert(PropertyType::I32, &Value::Bool(true)).unwrap(),
            Value::I32(1)
        );
        assert!(convert(PropertyType::F32, &Value::Bool(true)).is_err());
    }
}
