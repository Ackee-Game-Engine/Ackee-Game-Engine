//! The gameplay maths of Phase 37c: each node is the `ackee_core::mathf` function both SDKs
//! carry, so a graph gets the same bits as Rust and C++ gameplay code. Bitwise operations wrap
//! their shift as `wrapping_shl` does.

use ackee_core::mathf::{self, Stream};

use super::value::Value;
use crate::registry::MathFn;

macro_rules! bitwise {
    ($func:expr, $args:expr, $($variant:ident),*) => {
        match ($func, $args) {
            $(
                (MathFn::BitAnd, [Value::$variant(a), Value::$variant(b)]) => return Some(Ok(Value::$variant(a & b))),
                (MathFn::BitOr, [Value::$variant(a), Value::$variant(b)]) => return Some(Ok(Value::$variant(a | b))),
                (MathFn::BitXor, [Value::$variant(a), Value::$variant(b)]) => return Some(Ok(Value::$variant(a ^ b))),
                (MathFn::BitNot, [Value::$variant(v)]) => return Some(Ok(Value::$variant(!v))),
                (MathFn::ShiftLeft, [Value::$variant(v), Value::I32(s)]) => return Some(Ok(Value::$variant(v.wrapping_shl(*s as u32)))),
                (MathFn::ShiftRight, [Value::$variant(v), Value::I32(s)]) => return Some(Ok(Value::$variant(v.wrapping_shr(*s as u32)))),
            )*
            _ => {}
        }
    };
}

/// A Phase 37c operation on `args`, or `None` when `func` is not one of them.
pub(super) fn gameplay(func: MathFn, args: &[Value]) -> Option<Result<Value, String>> {
    use MathFn::*;
    use Value as V;
    bitwise!(func, args, I32, I64, U32, U64);
    Some(Ok(match (func, args) {
        (Sign, [V::F32(x)]) => V::F32(mathf::sign(*x)),
        (Sign, [V::I32(x)]) => V::I32(mathf::sign_i32(*x)),
        (Frac, [V::F32(x)]) => V::F32(mathf::frac(*x)),
        (Wrap, [V::F32(x), V::F32(min), V::F32(max)]) => V::F32(mathf::wrap(*x, *min, *max)),
        (MapRange, [V::F32(v), V::F32(a), V::F32(b), V::F32(c), V::F32(d)]) => {
            V::F32(mathf::map_range(*v, *a, *b, *c, *d))
        }
        (MapRangeClamped, [V::F32(v), V::F32(a), V::F32(b), V::F32(c), V::F32(d)]) => {
            V::F32(mathf::map_range_clamped(*v, *a, *b, *c, *d))
        }
        (
            InRange,
            [
                V::F32(v),
                V::F32(min),
                V::F32(max),
                V::Bool(lo),
                V::Bool(hi),
            ],
        ) => V::Bool(mathf::in_range(*v, *min, *max, *lo, *hi)),
        (NearlyEqual, [V::F32(a), V::F32(b), V::F32(tolerance)]) => {
            V::Bool(mathf::nearly_equal(*a, *b, *tolerance))
        }
        (SmoothStep, [V::F32(e0), V::F32(e1), V::F32(x)]) => {
            V::F32(mathf::smooth_step(*e0, *e1, *x))
        }
        (Step, [V::F32(edge), V::F32(x)]) => V::F32(mathf::step(*edge, *x)),
        (Log, [V::F32(x), V::F32(base)]) => V::F32(mathf::log(*x, *base)),
        (Log2, [V::F32(x)]) => V::F32(mathf::log2(*x)),
        (InterpTo, [V::F32(c), V::F32(t), V::F32(dt), V::F32(speed)]) => {
            V::F32(mathf::interp_to(*c, *t, *dt, *speed))
        }
        (InterpTo, [V::Vec2(c), V::Vec2(t), V::F32(dt), V::F32(speed)]) => {
            V::Vec2(mathf::interp_to_vec2(*c, *t, *dt, *speed))
        }
        (InterpTo, [V::Vec3(c), V::Vec3(t), V::F32(dt), V::F32(speed)]) => {
            V::Vec3(mathf::interp_to_vec3(*c, *t, *dt, *speed))
        }
        (InterpTo, [V::Quat(c), V::Quat(t), V::F32(dt), V::F32(speed)]) => {
            V::Quat(mathf::interp_to_quat(*c, *t, *dt, *speed))
        }
        (Reflect, [V::Vec3(v), V::Vec3(n)]) => V::Vec3(mathf::reflect(*v, *n)),
        (Project, [V::Vec3(v), V::Vec3(onto)]) => V::Vec3(mathf::project(*v, *onto)),
        (ProjectOnPlane, [V::Vec3(v), V::Vec3(n)]) => V::Vec3(mathf::project_on_plane(*v, *n)),
        (Angle, [V::Vec3(a), V::Vec3(b)]) => V::F32(mathf::angle(*a, *b)),
        (ClampLength, [V::Vec3(v), V::F32(max)]) => V::Vec3(mathf::clamp_length3(*v, *max)),
        (ClampLength, [V::Vec2(v), V::F32(max)]) => V::Vec2(mathf::clamp_length2(*v, *max)),
        (RotateAround, [V::Vec3(p), V::Vec3(pivot), V::Vec3(axis), V::F32(angle)]) => {
            V::Vec3(mathf::rotate_around(*p, *pivot, *axis, *angle))
        }
        (FromEuler, [V::Vec3(euler)]) => V::Quat(mathf::quat_from_euler(*euler)),
        (ToEuler, [V::Quat(q)]) => V::Vec3(mathf::quat_to_euler(*q)),
        (Forward, [V::Quat(q)]) => V::Vec3(mathf::forward(*q)),
        (Right, [V::Quat(q)]) => V::Vec3(mathf::right(*q)),
        (Up, [V::Quat(q)]) => V::Vec3(mathf::up(*q)),
        // Not an `ackee_core::mathf` function, and so outside its fingerprint: the VM's look-at
        // rotation with +Y up, which agrees with the SDKs' look-at helpers to rounding.
        (FindLookAt, [from @ V::Vec3(_), to @ V::Vec3(_)]) => {
            return Some(super::math::math(
                LookAt,
                ackee_reflect::PropertyType::Quat,
                &[from.clone(), to.clone(), V::Vec3([0.0, 1.0, 0.0])],
            ));
        }
        (
            Sign | Frac | Wrap | MapRange | MapRangeClamped | InRange | NearlyEqual | SmoothStep
            | Step | Log | Log2 | BitAnd | BitOr | BitXor | BitNot | ShiftLeft | ShiftRight
            | InterpTo | Reflect | Project | ProjectOnPlane | Angle | ClampLength | RotateAround
            | FromEuler | ToEuler | Forward | Right | Up | FindLookAt,
            _,
        ) => return Some(Err(super::math::wrong(func, args))),
        _ => return None,
    }))
}

/// A draw from a stream: `args` is the stream's state and then the node's inputs. Answers the
/// value and the stream's next state.
pub(super) fn random(func: MathFn, args: &[Value]) -> Result<(Value, u64), String> {
    use Value as V;
    let (Some(V::U64(state)), rest) = (args.first(), args.get(1..).unwrap_or_default()) else {
        return Err("a random stream is a u64".to_owned());
    };
    let mut stream = Stream::new(*state);
    let value = match (func, rest) {
        (MathFn::RandomInt, [V::I32(min), V::I32(max)]) => V::I32(stream.int_in_range(*min, *max)),
        (MathFn::RandomFloat, [V::F32(min), V::F32(max)]) => {
            V::F32(stream.float_in_range(*min, *max))
        }
        (MathFn::RandomBool, []) => V::Bool(stream.bool()),
        (MathFn::RandomUnitVector, []) => V::Vec3(stream.unit_vector()),
        (MathFn::RandomPointInBox, [V::Vec3(min), V::Vec3(max)]) => {
            V::Vec3(stream.point_in_box(*min, *max))
        }
        _ => return Err(super::math::wrong(func, args)),
    };
    Ok((value, stream.state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(func: MathFn, args: &[Value]) -> Value {
        gameplay(func, args)
            .expect("a gameplay operation")
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn f(v: Value) -> f32 {
        v.as_f32().unwrap()
    }

    fn v3(v: Value) -> [f32; 3] {
        match v {
            Value::Vec3(v) => v,
            other => panic!("{other:?}"),
        }
    }

    /// `ackee_core::mathf::fingerprint`, computed through the VM's operations instead: the
    /// graph nodes give the bits the SDKs pin.
    #[test]
    fn the_nodes_give_the_pinned_fingerprint() {
        use MathFn::*;
        use Value as V;
        let mut hash: u32 = 0x811c_9dc5;
        let mut feed = |value: f32| {
            for byte in value.to_bits().to_le_bytes() {
                hash ^= u32::from(byte);
                hash = hash.wrapping_mul(0x0100_0193);
            }
        };
        let flag = |v: Value| f32::from(u8::from(v.as_bool().unwrap()));
        for x in [
            -7.25f32,
            -1.0,
            -0.333_333_34,
            0.0,
            0.1,
            0.5,
            1.0,
            2.75,
            100.0,
        ] {
            let fx = V::F32(x);
            feed(f(run(Sign, std::slice::from_ref(&fx))));
            feed(run(Sign, &[V::I32(x as i32)]).as_i32().unwrap() as f32);
            feed(f(run(Frac, std::slice::from_ref(&fx))));
            feed(f(run(Wrap, &[fx.clone(), V::F32(-1.5), V::F32(2.25)])));
            let ranges = [V::F32(-2.0), V::F32(3.0), V::F32(10.0), V::F32(-10.0)];
            let mut args = vec![fx.clone()];
            args.extend(ranges.iter().cloned());
            feed(f(run(MapRange, &args)));
            feed(f(run(MapRangeClamped, &args)));
            feed(flag(run(
                InRange,
                &[
                    fx.clone(),
                    V::F32(-1.0),
                    V::F32(1.0),
                    V::Bool(true),
                    V::Bool(false),
                ],
            )));
            feed(flag(run(
                NearlyEqual,
                &[fx.clone(), V::F32(0.1), V::F32(1.0e-3)],
            )));
            feed(f(run(SmoothStep, &[V::F32(-1.0), V::F32(2.0), fx.clone()])));
            feed(f(run(Step, &[V::F32(0.5), fx.clone()])));
            // Neither `exp` nor the alpha has a node of its own: `InterpTo` uses both.
            feed(mathf::exp(x));
            feed(mathf::interp_alpha(x, 3.0));
            feed(f(run(
                InterpTo,
                &[fx.clone(), V::F32(4.0), V::F32(1.0 / 60.0), V::F32(5.0)],
            )));
            let v = [x, 1.0 - x, 0.5 * x];
            let moved = run(
                InterpTo,
                &[
                    V::Vec2([v[0], v[1]]),
                    V::Vec2([3.0, -2.0]),
                    V::F32(0.1),
                    V::F32(2.0),
                ],
            );
            let Value::Vec2(moved) = moved else { panic!() };
            moved.into_iter().for_each(&mut feed);
            let vectors = [
                run(
                    InterpTo,
                    &[
                        V::Vec3(v),
                        V::Vec3([3.0, -2.0, 1.0]),
                        V::F32(0.1),
                        V::F32(2.0),
                    ],
                ),
                run(Reflect, &[V::Vec3(v), V::Vec3([0.0, 1.0, 0.0])]),
                run(Project, &[V::Vec3(v), V::Vec3([1.0, 2.0, 2.0])]),
                run(ProjectOnPlane, &[V::Vec3(v), V::Vec3([1.0, 2.0, 2.0])]),
                run(ClampLength, &[V::Vec3(v), V::F32(1.5)]),
            ];
            for vector in vectors {
                v3(vector).into_iter().for_each(&mut feed);
            }
            let Value::Vec2(short) = run(ClampLength, &[V::Vec2([v[0], v[1]]), V::F32(1.5)]) else {
                panic!()
            };
            short.into_iter().for_each(&mut feed);
            let q = {
                // The fingerprint's own normalization of its test rotation, step by step.
                let raw = [x, 0.25, -0.5, 1.0];
                let d = raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2] + raw[3] * raw[3];
                let inv = 1.0 / d.sqrt();
                raw.map(|c| c * inv)
            };
            let Value::Quat(turned) = run(
                InterpTo,
                &[
                    V::Quat([0.0, 0.0, 0.0, 1.0]),
                    V::Quat(q),
                    V::F32(0.05),
                    V::F32(4.0),
                ],
            ) else {
                panic!()
            };
            turned.into_iter().for_each(&mut feed);
            for func in [Forward, Right, Up] {
                v3(run(func, &[V::Quat(q)])).into_iter().for_each(&mut feed);
            }
        }
        for x in [-200.0, -103.5, -87.5, -20.0, 20.0, 88.0, 89.0] {
            feed(mathf::exp(x));
        }
        let mut state = 0xACE;
        let mut draw = |func: MathFn, rest: &[Value]| {
            let mut args = vec![V::U64(state)];
            args.extend(rest.iter().cloned());
            let (value, next) = random(func, &args).unwrap();
            state = next;
            value
        };
        for _ in 0..16 {
            feed(draw(RandomInt, &[V::I32(-5), V::I32(12)]).as_i32().unwrap() as f32);
            feed(f(draw(RandomFloat, &[V::F32(-2.0), V::F32(3.0)])));
            feed(flag(draw(RandomBool, &[])));
            v3(draw(RandomUnitVector, &[]))
                .into_iter()
                .for_each(&mut feed);
            v3(draw(
                RandomPointInBox,
                &[V::Vec3([-1.0, 0.0, 2.0]), V::Vec3([1.0, 4.0, 3.0])],
            ))
            .into_iter()
            .for_each(&mut feed);
        }
        assert_eq!(hash, mathf::MATHF_FINGERPRINT, "{hash:#010x}");
    }

    #[test]
    fn bitwise_operations_wrap_their_shift() {
        use MathFn::*;
        assert_eq!(
            run(BitAnd, &[Value::U32(0b1100), Value::U32(0b1010)]),
            Value::U32(0b1000)
        );
        assert_eq!(run(BitNot, &[Value::I32(0)]), Value::I32(-1));
        assert_eq!(
            run(ShiftLeft, &[Value::I32(1), Value::I32(33)]),
            Value::I32(2)
        );
        assert_eq!(
            run(ShiftRight, &[Value::I32(-8), Value::I32(1)]),
            Value::I32(-4)
        );
        assert_eq!(
            run(ShiftRight, &[Value::U64(u64::MAX), Value::I32(63)]),
            Value::U64(1)
        );
        assert!(
            gameplay(BitAnd, &[Value::F32(1.0), Value::F32(1.0)])
                .unwrap()
                .is_err()
        );
        assert!(gameplay(MathFn::Add, &[Value::I32(1), Value::I32(1)]).is_none());
    }
}
