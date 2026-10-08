//! Map and set operations (Phase 37g). A map is an array of `{Key, Value}` entries and a set an
//! array of `{Key}` entries, both sorted by key, so a lookup is a binary search and iteration
//! goes in key order everywhere. Keys are integers, strings (by their bytes), entities or enum
//! values.

use std::cmp::Ordering;
use std::sync::Arc;

use super::value::Value;
use crate::registry::MathFn;

fn key_order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::I32(a), Value::I32(b)) | (Value::Enum(a), Value::Enum(b)) => a.cmp(b),
        (Value::I64(a), Value::I64(b)) => a.cmp(b),
        (Value::U32(a), Value::U32(b)) => a.cmp(b),
        (Value::U64(a), Value::U64(b)) | (Value::Entity(a), Value::Entity(b)) => a.cmp(b),
        (Value::String(a), Value::String(b)) => a.as_bytes().cmp(b.as_bytes()),
        // The compiler admits only those key types, so this orders nothing real.
        _ => Ordering::Equal,
    }
}

fn entries(value: &Value) -> Result<&Vec<Value>, String> {
    match value {
        Value::Array(items) => Ok(items),
        other => Err(format!(
            "a map or set was expected, not a {}",
            other.kind_name()
        )),
    }
}

fn field<'a>(entry: &'a Value, name: &str) -> Option<&'a Value> {
    match entry {
        Value::Struct(fields) => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn key_of(entry: &Value) -> &Value {
    field(entry, "Key").unwrap_or(entry)
}

/// Where `key` is, or where it would go.
fn search(items: &[Value], key: &Value) -> Result<usize, usize> {
    items.binary_search_by(|entry| key_order(key_of(entry), key))
}

fn map_entry(key: &Value, value: &Value) -> Value {
    Value::Struct(Arc::new(vec![
        ("Key".to_owned(), key.clone()),
        ("Value".to_owned(), value.clone()),
    ]))
}

fn set_entry(key: &Value) -> Value {
    Value::Struct(Arc::new(vec![("Key".to_owned(), key.clone())]))
}

fn with(collection: &Value, change: impl FnOnce(&mut Vec<Value>)) -> Result<Value, String> {
    let mut items = match collection {
        Value::Array(items) => Arc::clone(items),
        other => {
            return Err(format!(
                "a map or set was expected, not a {}",
                other.kind_name()
            ));
        }
    };
    change(Arc::make_mut(&mut items));
    Ok(Value::Array(items))
}

fn keys_of(items: &[Value]) -> Vec<&Value> {
    items.iter().map(key_of).collect()
}

/// Merges two sorted sets: `keep_a` keeps keys only in A, `keep_both` keys in both, `keep_b`
/// keys only in B.
fn merge(a: &[Value], b: &[Value], keep_a: bool, keep_both: bool, keep_b: bool) -> Vec<Value> {
    let (a, b) = (keys_of(a), keys_of(b));
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() || j < b.len() {
        let order = match (a.get(i), b.get(j)) {
            (Some(x), Some(y)) => key_order(x, y),
            (Some(_), None) => Ordering::Less,
            _ => Ordering::Greater,
        };
        match order {
            Ordering::Less => {
                if keep_a {
                    out.push(set_entry(a[i]));
                }
                i += 1;
            }
            Ordering::Greater => {
                if keep_b {
                    out.push(set_entry(b[j]));
                }
                j += 1;
            }
            Ordering::Equal => {
                if keep_both {
                    out.push(set_entry(a[i]));
                }
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// A map or set operation with one output, or `None` when `func` is not one.
pub(super) fn collection_op(func: MathFn, args: &[Value]) -> Option<Result<Value, String>> {
    use MathFn::*;
    let length = |items: &Vec<Value>| Value::I32(i32::try_from(items.len()).unwrap_or(i32::MAX));
    let result = match (func, args) {
        (MapAdd, [map, key, value]) => with(map, |items| match search(items, key) {
            Ok(at) => items[at] = map_entry(key, value),
            Err(at) => items.insert(at, map_entry(key, value)),
        }),
        (MapRemove | SetRemove, [collection, key]) => with(collection, |items| {
            if let Ok(at) = search(items, key) {
                items.remove(at);
            }
        }),
        (MapContains | SetContains, [collection, key]) => {
            entries(collection).map(|items| Value::Bool(search(items, key).is_ok()))
        }
        (MapLength | SetLength, [collection]) => entries(collection).map(length),
        (MapKeys | SetToArray, [collection]) => entries(collection)
            .map(|items| Value::Array(Arc::new(items.iter().map(|e| key_of(e).clone()).collect()))),
        (MapValues, [map]) => entries(map).map(|items| {
            Value::Array(Arc::new(
                items
                    .iter()
                    .filter_map(|e| field(e, "Value").cloned())
                    .collect(),
            ))
        }),
        (MapClear | SetClear, [collection]) => {
            entries(collection).map(|_| Value::Array(Arc::new(Vec::new())))
        }
        (SetAdd, [set, key]) => with(set, |items| {
            if let Err(at) = search(items, key) {
                items.insert(at, set_entry(key));
            }
        }),
        (SetUnion | SetIntersection | SetDifference, [a, b]) => match (entries(a), entries(b)) {
            (Ok(a), Ok(b)) => Ok(Value::Array(Arc::new(match func {
                SetUnion => merge(a, b, true, true, true),
                SetIntersection => merge(a, b, false, true, false),
                _ => merge(a, b, true, false, false),
            }))),
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        (
            MapAdd | MapRemove | MapContains | MapLength | MapKeys | MapValues | MapClear | SetAdd
            | SetRemove | SetContains | SetLength | SetToArray | SetClear | SetUnion
            | SetIntersection | SetDifference,
            _,
        ) => Err(format!("`{func:?}` has the wrong number of operands")),
        _ => return None,
    };
    Some(result)
}

/// `MapFind`: the value (the default when absent, which `zero` gives) and whether it was there.
pub(super) fn find(args: &[Value], zero: Value) -> Result<[Value; 2], String> {
    let [map, key] = args else {
        return Err("`MapFind` takes a map and a key".to_owned());
    };
    let items = entries(map)?;
    Ok(match search(items, key) {
        Ok(at) => [
            field(&items[at], "Value").cloned().unwrap_or(zero),
            Value::Bool(true),
        ],
        Err(_) => [zero, Value::Bool(false)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(func: MathFn, args: &[Value]) -> Value {
        collection_op(func, args).unwrap().unwrap()
    }

    fn s(text: &str) -> Value {
        Value::String(text.into())
    }

    #[test]
    fn maps_keep_their_keys_sorted_and_replace_values() {
        let mut map = Value::Array(Arc::new(Vec::new()));
        for (k, v) in [("pear", 3), ("apple", 1), ("fig", 2), ("apple", 9)] {
            map = run(MathFn::MapAdd, &[map, s(k), Value::I32(v)]);
        }
        assert_eq!(run(MathFn::MapLength, &[map.clone()]), Value::I32(3));
        assert_eq!(
            run(MathFn::MapKeys, &[map.clone()]),
            Value::Array(Arc::new(vec![s("apple"), s("fig"), s("pear")]))
        );
        assert_eq!(
            run(MathFn::MapValues, &[map.clone()]),
            Value::Array(Arc::new(vec![Value::I32(9), Value::I32(2), Value::I32(3)]))
        );
        assert_eq!(
            find(&[map.clone(), s("fig")], Value::I32(0)).unwrap(),
            [Value::I32(2), Value::Bool(true)]
        );
        assert_eq!(
            find(&[map.clone(), s("kiwi")], Value::I32(0)).unwrap(),
            [Value::I32(0), Value::Bool(false)]
        );
        let smaller = run(MathFn::MapRemove, &[map.clone(), s("fig")]);
        assert_eq!(
            run(MathFn::MapContains, &[smaller, s("fig")]),
            Value::Bool(false)
        );
        assert_eq!(
            run(MathFn::MapContains, &[map, s("fig")]),
            Value::Bool(true),
            "unchanged"
        );
    }

    #[test]
    fn sets_combine_in_key_order() {
        let set = |keys: &[i32]| {
            keys.iter()
                .fold(Value::Array(Arc::new(Vec::new())), |set, k| {
                    run(MathFn::SetAdd, &[set, Value::I32(*k)])
                })
        };
        let a = set(&[5, 1, 3, 1]);
        let b = set(&[3, 4, 5]);
        let ints = |values: &[i32]| {
            Value::Array(Arc::new(values.iter().map(|v| Value::I32(*v)).collect()))
        };
        assert_eq!(
            run(MathFn::SetToArray, std::slice::from_ref(&a)),
            ints(&[1, 3, 5])
        );
        let union = run(MathFn::SetUnion, &[a.clone(), b.clone()]);
        assert_eq!(run(MathFn::SetToArray, &[union]), ints(&[1, 3, 4, 5]));
        let both = run(MathFn::SetIntersection, &[a.clone(), b.clone()]);
        assert_eq!(run(MathFn::SetToArray, &[both]), ints(&[3, 5]));
        let only = run(MathFn::SetDifference, &[a, b]);
        assert_eq!(run(MathFn::SetToArray, &[only]), ints(&[1]));
    }
}
