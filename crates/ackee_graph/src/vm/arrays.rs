//! Array operations (Phase 37a). Arrays are shared values, so an operation that changes one
//! copies it first only when another register still holds it. Indices are `i32` pins; one out
//! of range is an error that names it, as Rust's indexing would panic.

use std::cmp::Ordering;
use std::sync::Arc;

use super::value::Value;
use crate::registry::MathFn;

/// The array operation `func` on `args`, or `None` when `func` is not one.
pub(super) fn array_op(func: MathFn, args: &[Value]) -> Option<Result<Value, String>> {
    use MathFn::*;
    let result = match (func, args) {
        (ArrayGet, [array, index]) => get(array, index),
        (ArraySet, [array, index, item]) => with(array, |items| {
            let at = position(items.len(), index, false)?;
            items[at] = item.clone();
            Ok(())
        }),
        (ArrayLength, [array]) => items(array).map(|i| Value::I32(clamp_len(i.len()))),
        (ArrayIsEmpty, [array]) => items(array).map(|i| Value::Bool(i.is_empty())),
        (ArrayLast, [array]) => items(array).and_then(|i| {
            i.last()
                .cloned()
                .ok_or_else(|| "`Last` of an empty array".to_owned())
        }),
        (ArrayAdd, [array, item]) => with(array, |items| {
            items.push(item.clone());
            Ok(())
        }),
        (ArrayInsert, [array, index, item]) => with(array, |items| {
            let at = position(items.len(), index, true)?;
            items.insert(at, item.clone());
            Ok(())
        }),
        (ArrayRemoveAt, [array, index]) => with(array, |items| {
            let at = position(items.len(), index, false)?;
            items.remove(at);
            Ok(())
        }),
        (ArrayRemoveItem, [array, item]) => with(array, |items| {
            items.retain(|i| i != item);
            Ok(())
        }),
        (ArrayClear, [array]) => items(array).map(|_| Value::Array(Arc::new(Vec::new()))),
        (ArrayFind, [array, item]) => items(array).map(|i| {
            Value::I32(
                i.iter()
                    .position(|v| v == item)
                    .map_or(-1, |at| clamp_len(at)),
            )
        }),
        (ArrayContains, [array, item]) => items(array).map(|i| Value::Bool(i.contains(item))),
        (ArrayShuffle, [array, seed]) => {
            let seed = match seed {
                Value::U64(s) => *s,
                other => return Some(Err(format!("a seed is a u64, not a {}", other.kind_name()))),
            };
            with(array, |items| {
                shuffle(items, seed);
                Ok(())
            })
        }
        (ArraySort, [array]) => with(array, sort),
        (
            ArrayGet | ArraySet | ArrayLength | ArrayIsEmpty | ArrayLast | ArrayAdd | ArrayInsert
            | ArrayRemoveAt | ArrayRemoveItem | ArrayClear | ArrayFind | ArrayContains
            | ArrayShuffle | ArraySort,
            _,
        ) => Err(format!("`{func:?}` has the wrong number of operands")),
        _ => return None,
    };
    Some(result)
}

fn clamp_len(len: usize) -> i32 {
    i32::try_from(len).unwrap_or(i32::MAX)
}

fn items(array: &Value) -> Result<&Vec<Value>, String> {
    match array {
        Value::Array(items) => Ok(items),
        other => Err(format!(
            "an array was expected, not a {}",
            other.kind_name()
        )),
    }
}

/// The index an `i32` pin names in an array of `len`; `end` allows `len` itself (an insert at
/// the end).
fn position(len: usize, index: &Value, end: bool) -> Result<usize, String> {
    let Some(index) = index.as_i32() else {
        return Err("an index is an i32".to_owned());
    };
    let limit = if end { len } else { len.saturating_sub(1) };
    match usize::try_from(index) {
        Ok(at) if at <= limit && (end || len > 0) => Ok(at),
        _ => Err(format!(
            "index {index} is out of range for an array of {len}"
        )),
    }
}

fn get(array: &Value, index: &Value) -> Result<Value, String> {
    let items = items(array)?;
    let at = position(items.len(), index, false)?;
    Ok(items[at].clone())
}

/// The array with `change` made to it: in place when nothing else holds it.
fn with(
    array: &Value,
    change: impl FnOnce(&mut Vec<Value>) -> Result<(), String>,
) -> Result<Value, String> {
    let mut items = Arc::clone(match array {
        Value::Array(items) => items,
        other => {
            return Err(format!(
                "an array was expected, not a {}",
                other.kind_name()
            ));
        }
    });
    change(Arc::make_mut(&mut items))?;
    Ok(Value::Array(items))
}

/// SplitMix64, the engine's seeded stream (as ADR 0045 draws from it).
fn split_mix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Fisher-Yates from the last element down, each swap partner drawn from the stream.
fn shuffle(items: &mut [Value], seed: u64) {
    let mut state = seed;
    for i in (1..items.len()).rev() {
        let j = (split_mix(&mut state) % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// A stable sort of numbers of one kind (floats in IEEE total order, so a NaN has a place) or
/// of strings by their bytes.
fn sort(items: &mut Vec<Value>) -> Result<(), String> {
    fn order(a: &Value, b: &Value) -> Option<Ordering> {
        Some(match (a, b) {
            (Value::I32(a), Value::I32(b)) => a.cmp(b),
            (Value::I64(a), Value::I64(b)) => a.cmp(b),
            (Value::U32(a), Value::U32(b)) => a.cmp(b),
            (Value::U64(a), Value::U64(b)) => a.cmp(b),
            (Value::F32(a), Value::F32(b)) => a.total_cmp(b),
            (Value::F64(a), Value::F64(b)) => a.total_cmp(b),
            (Value::Enum(a), Value::Enum(b)) => a.cmp(b),
            (Value::String(a), Value::String(b)) => a.cmp(b),
            (Value::Asset(a), Value::Asset(b)) => a.cmp(b),
            _ => return None,
        })
    }
    if let Some(bad) = items
        .windows(2)
        .find(|pair| order(&pair[0], &pair[1]).is_none())
    {
        return Err(format!("a {} can't be sorted", bad[0].kind_name()));
    }
    if let [only] = items.as_slice()
        && order(only, only).is_none()
    {
        return Err(format!("a {} can't be sorted", only.kind_name()));
    }
    items.sort_by(|a, b| order(a, b).unwrap_or(Ordering::Equal));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ints(values: &[i32]) -> Value {
        Value::Array(Arc::new(values.iter().map(|&v| Value::I32(v)).collect()))
    }

    fn run(func: MathFn, args: &[Value]) -> Result<Value, String> {
        array_op(func, args).expect("an array operation")
    }

    #[test]
    fn arrays_change_as_vec_does() {
        let mut expected = vec![3, 1, 2];
        let array = ints(&expected);
        assert_eq!(
            run(MathFn::ArrayLength, &[array.clone()]),
            Ok(Value::I32(3))
        );
        assert_eq!(
            run(MathFn::ArrayGet, &[array.clone(), Value::I32(1)]),
            Ok(Value::I32(1))
        );
        expected.push(9);
        let added = run(MathFn::ArrayAdd, &[array.clone(), Value::I32(9)]).unwrap();
        assert_eq!(added, ints(&expected));
        assert_eq!(array, ints(&[3, 1, 2]), "the original is unchanged");
        expected.insert(0, 7);
        let inserted = run(MathFn::ArrayInsert, &[added, Value::I32(0), Value::I32(7)]).unwrap();
        assert_eq!(inserted, ints(&expected));
        expected.remove(2);
        let removed = run(MathFn::ArrayRemoveAt, &[inserted, Value::I32(2)]).unwrap();
        assert_eq!(removed, ints(&expected));
        assert_eq!(
            run(MathFn::ArrayFind, &[removed.clone(), Value::I32(2)]),
            Ok(Value::I32(
                expected.iter().position(|&v| v == 2).unwrap() as i32
            ))
        );
        assert_eq!(
            run(MathFn::ArrayFind, &[removed.clone(), Value::I32(5)]),
            Ok(Value::I32(-1))
        );
        expected.sort();
        assert_eq!(run(MathFn::ArraySort, &[removed]), Ok(ints(&expected)));
        assert!(run(MathFn::ArrayGet, &[ints(&[1]), Value::I32(1)]).is_err());
        assert!(run(MathFn::ArrayGet, &[ints(&[1]), Value::I32(-1)]).is_err());
        assert!(run(MathFn::ArrayLast, &[ints(&[])]).is_err());
        assert_eq!(
            run(
                MathFn::ArrayInsert,
                &[ints(&[]), Value::I32(0), Value::I32(4)]
            ),
            Ok(ints(&[4]))
        );
    }

    #[test]
    fn a_shuffle_follows_its_seed_and_a_sort_keeps_equal_keys_in_order() {
        let array = ints(&(0..20).collect::<Vec<_>>());
        let once = run(MathFn::ArrayShuffle, &[array.clone(), Value::U64(7)]).unwrap();
        let again = run(MathFn::ArrayShuffle, &[array.clone(), Value::U64(7)]).unwrap();
        let other = run(MathFn::ArrayShuffle, &[array.clone(), Value::U64(8)]).unwrap();
        assert_eq!(once, again);
        assert_ne!(once, other);
        assert_ne!(once, array);
        // Pinned: the order is part of every replay of a graph that shuffles.
        let Value::Array(items) = &once else { panic!() };
        let order: Vec<i32> = items.iter().map(|v| v.as_i32().unwrap()).collect();
        assert_eq!(order.len(), 20);
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<_>>());

        let words = Value::Array(Arc::new(
            ["b", "a", "b", "a"]
                .iter()
                .map(|s| Value::String((*s).into()))
                .collect(),
        ));
        assert_eq!(
            run(MathFn::ArraySort, &[words]),
            Ok(Value::Array(Arc::new(
                ["a", "a", "b", "b"]
                    .iter()
                    .map(|s| Value::String((*s).into()))
                    .collect()
            )))
        );
        let mixed = Value::Array(Arc::new(vec![Value::I32(1), Value::Bool(true)]));
        assert!(run(MathFn::ArraySort, &[mixed]).is_err());
    }
}
