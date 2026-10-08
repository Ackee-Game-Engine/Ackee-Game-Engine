//! The text helpers of Phase 37d: each node is the `ackee_core::strings` function both SDKs
//! carry, so a graph cuts, joins and parses text exactly as Rust and C++ gameplay code does.

use std::sync::Arc;

use ackee_core::strings;

use super::value::Value;
use crate::registry::MathFn;

fn text(value: &Value) -> Option<&str> {
    match value {
        Value::String(s) => Some(s),
        _ => None,
    }
}

fn texts(value: &Value) -> Option<Vec<&str>> {
    match value {
        Value::Array(items) => items.iter().map(text).collect(),
        _ => None,
    }
}

fn string(s: impl Into<Arc<str>>) -> Value {
    Value::String(s.into())
}

/// A Phase 37d operation with one output on `args`, or `None` when `func` is not one.
pub(super) fn text_op(func: MathFn, args: &[Value]) -> Option<Result<Value, String>> {
    use MathFn::*;
    let wrong = || Some(Err(super::math::wrong(func, args)));
    let t = |i: usize| args.get(i).and_then(text);
    Some(Ok(match func {
        Substring => match (t(0), args.get(1), args.get(2)) {
            (Some(s), Some(Value::I32(start)), Some(Value::I32(count))) => {
                string(strings::substring(s, *start, *count))
            }
            _ => return wrong(),
        },
        Split => match (t(0), t(1)) {
            (Some(s), Some(separator)) => Value::Array(Arc::new(
                strings::split(s, separator)
                    .into_iter()
                    .map(string)
                    .collect(),
            )),
            _ => return wrong(),
        },
        Join => match (args.first().and_then(texts), t(1)) {
            (Some(pieces), Some(separator)) => string(strings::join(&pieces, separator)),
            _ => return wrong(),
        },
        Replace => match (t(0), t(1), t(2)) {
            (Some(s), Some(from), Some(to)) => string(strings::replace(s, from, to)),
            _ => return wrong(),
        },
        Find => match (t(0), t(1)) {
            (Some(s), Some(part)) => Value::I32(strings::find(s, part)),
            _ => return wrong(),
        },
        Upper | Lower | Trim => match t(0) {
            Some(s) => string(match func {
                Upper => strings::upper(s),
                Lower => strings::lower(s),
                _ => strings::trim(s),
            }),
            None => return wrong(),
        },
        StartsWith | EndsWith => match (t(0), t(1)) {
            (Some(s), Some(part)) => Value::Bool(if func == StartsWith {
                strings::starts_with(s, part)
            } else {
                strings::ends_with(s, part)
            }),
            _ => return wrong(),
        },
        Compare => match (t(0), t(1)) {
            (Some(a), Some(b)) => Value::I32(strings::compare(a, b)),
            _ => return wrong(),
        },
        Format => match args.split_first() {
            Some((Value::String(format), rest)) => {
                let Some(rest) = rest.iter().map(text).collect::<Option<Vec<_>>>() else {
                    return wrong();
                };
                string(strings::format(format, &rest))
            }
            _ => return wrong(),
        },
        _ => return None,
    }))
}

/// `ParseInt` and `ParseFloat`: the number (0 when the text isn't one) and whether it was.
pub(super) fn parse(func: MathFn, args: &[Value]) -> Option<Result<[Value; 2], String>> {
    let parsed = match (func, args) {
        (MathFn::ParseInt, [Value::String(s)]) => match strings::parse_int(s) {
            Some(v) => [Value::I32(v), Value::Bool(true)],
            None => [Value::I32(0), Value::Bool(false)],
        },
        (MathFn::ParseFloat, [Value::String(s)]) => match strings::parse_float(s) {
            Some(v) => [Value::F32(v), Value::Bool(true)],
            None => [Value::F32(0.0), Value::Bool(false)],
        },
        (MathFn::ParseInt | MathFn::ParseFloat, _) => {
            return Some(Err(super::math::wrong(func, args)));
        }
        _ => return None,
    };
    Some(Ok(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(func: MathFn, args: &[Value]) -> Value {
        text_op(func, args)
            .expect("a text operation")
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn s(text: &str) -> Value {
        string(text)
    }

    fn unwrap_text(value: Value) -> String {
        value.as_str().unwrap().to_owned()
    }

    /// `ackee_core::strings::fingerprint`, computed through the VM's operations instead: the
    /// graph's string nodes give the bytes the SDKs pin.
    #[test]
    fn the_nodes_give_the_pinned_fingerprint() {
        use MathFn::*;
        let mut hash: u32 = 0x811c_9dc5;
        let mut put = |data: &[u8]| {
            for byte in data {
                hash ^= u32::from(*byte);
                hash = hash.wrapping_mul(0x0100_0193);
            }
        };
        fn text(s: &str, put: &mut dyn FnMut(&[u8])) {
            put(s.as_bytes());
            put(&[0]);
        }
        let texts = [
            "",
            "Hello, World",
            "  padded\t\n",
            "a,b,,c",
            "ünïcödé ✓ ok",
            "-2147483648",
            "+12.5e-3",
            "{0} took {1}{{x}} {2}",
        ];
        for a in texts {
            let length = super::super::math::math(
                StringLength,
                ackee_reflect::PropertyType::String,
                &[s(a)],
            )
            .unwrap();
            put(&(length.as_i32().unwrap() as u32).to_le_bytes());
            for (start, count) in [(0, 3), (2, 100), (-1, 2), (50, 1), (1, -1)] {
                let piece = run(Substring, &[s(a), Value::I32(start), Value::I32(count)]);
                text(&unwrap_text(piece), &mut put);
            }
            for separator in [",", "", " "] {
                let pieces = run(Split, &[s(a), s(separator)]);
                let Value::Array(items) = &pieces else {
                    panic!()
                };
                put(&(items.len() as u32).to_le_bytes());
                text(&unwrap_text(run(Join, &[pieces.clone(), s("|")])), &mut put);
            }
            text(
                &unwrap_text(run(Replace, &[s(a), s(","), s(";;")])),
                &mut put,
            );
            text(&unwrap_text(run(Replace, &[s(a), s(""), s("x")])), &mut put);
            for part in ["o", "", "World", "✓", "zz"] {
                put(&run(Find, &[s(a), s(part)]).as_i32().unwrap().to_le_bytes());
                let starts = run(StartsWith, &[s(a), s(part)]).as_bool().unwrap();
                let ends = run(EndsWith, &[s(a), s(part)]).as_bool().unwrap();
                put(&[u8::from(starts), u8::from(ends)]);
            }
            for func in [Upper, Lower, Trim] {
                text(&unwrap_text(run(func, &[s(a)])), &mut put);
            }
            for b in texts {
                put(&run(Compare, &[s(a), s(b)]).as_i32().unwrap().to_le_bytes());
            }
            let [int, ok] = parse(ParseInt, &[s(a)]).unwrap().unwrap();
            put(&if ok.as_bool().unwrap() {
                let [b0, b1, b2, b3] = int.as_i32().unwrap().to_le_bytes();
                [1, b0, b1, b2, b3]
            } else {
                [0xFF; 5]
            });
            let [float, ok] = parse(ParseFloat, &[s(a)]).unwrap().unwrap();
            put(&if ok.as_bool().unwrap() {
                let [b0, b1, b2, b3] = float.as_f32().unwrap().to_bits().to_le_bytes();
                [1, b0, b1, b2, b3]
            } else {
                [0xFF; 5]
            });
            text(
                &unwrap_text(run(Format, &[s(a), s("A"), s("bb"), s("ccc")])),
                &mut put,
            );
        }
        for number in [
            "0",
            "-0",
            "+7",
            "007",
            "2147483647",
            "2147483648",
            "-2147483649",
            "1.5",
            ".5",
            "5.",
            ".",
            "1e10",
            "1e",
            "1e+2",
            "-3.4028236e38",
            "1e-50",
            "0.1",
            "inf",
            "nan",
            " 1",
            "1 ",
            "0x10",
            "1_000",
        ] {
            let [int, ok] = parse(ParseInt, &[s(number)]).unwrap().unwrap();
            let int = if ok.as_bool().unwrap() {
                i64::from(int.as_i32().unwrap())
            } else {
                -99
            };
            put(&int.to_le_bytes());
            let [float, ok] = parse(ParseFloat, &[s(number)]).unwrap().unwrap();
            let bits = if ok.as_bool().unwrap() {
                float.as_f32().unwrap().to_bits()
            } else {
                u32::MAX
            };
            put(&bits.to_le_bytes());
        }
        assert_eq!(hash, strings::STRINGS_FINGERPRINT, "{hash:#010x}");
    }

    #[test]
    fn wrong_operands_are_errors_and_other_functions_are_not_text() {
        assert!(text_op(MathFn::Upper, &[Value::I32(1)]).unwrap().is_err());
        assert!(text_op(MathFn::Join, &[s("x"), s(",")]).unwrap().is_err());
        assert!(text_op(MathFn::Add, &[s("a"), s("b")]).is_none());
        assert!(parse(MathFn::ParseInt, &[Value::I32(1)]).unwrap().is_err());
    }
}
