//! Struct and enum values (Phase 37b): building, splitting and changing structs, and enum
//! values to and from their names.

use std::sync::Arc;

use ackee_reflect::EnumDesc;

use super::value::Value;
use crate::registry::{EnumOp, StructOp};

fn fields_of(value: &Value) -> Result<&Arc<Vec<(String, Value)>>, String> {
    match value {
        Value::Struct(fields) => Ok(fields),
        other => Err(format!(
            "a struct was expected, not a {}",
            other.kind_name()
        )),
    }
}

/// The values a struct instruction leaves in its outputs, in order.
pub(super) fn struct_op(
    op: StructOp,
    names: &[String],
    args: &[Value],
) -> Result<Vec<Value>, String> {
    match op {
        StructOp::Make => {
            if names.len() != args.len() {
                return Err(format!(
                    "a struct of {} fields made from {} values",
                    names.len(),
                    args.len()
                ));
            }
            let fields = names.iter().cloned().zip(args.iter().cloned()).collect();
            Ok(vec![Value::Struct(Arc::new(fields))])
        }
        StructOp::Break => {
            let value = args.first().ok_or("`Break` needs a struct")?;
            let fields = fields_of(value)?;
            names
                .iter()
                .map(|name| {
                    fields
                        .iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| format!("the struct has no field `{name}`"))
                })
                .collect()
        }
        StructOp::SetMembers => {
            let (value, new) = args.split_first().ok_or("`Set Members` needs a struct")?;
            let mut fields = Arc::clone(fields_of(value)?);
            let changing = Arc::make_mut(&mut fields);
            for (name, item) in names.iter().zip(new) {
                let slot = changing
                    .iter_mut()
                    .find(|(n, _)| n == name)
                    .ok_or_else(|| format!("the struct has no field `{name}`"))?;
                slot.1 = item.clone();
            }
            Ok(vec![Value::Struct(fields)])
        }
    }
}

/// The values an enum instruction leaves in its outputs: a name, or a value and whether the
/// text named one.
pub(super) fn enum_op(op: EnumOp, desc: &EnumDesc, src: &Value) -> Result<Vec<Value>, String> {
    match op {
        EnumOp::ToString => {
            let value = src
                .as_i32()
                .ok_or_else(|| format!("an enum was expected, not a {}", src.kind_name()))?;
            // A number the enum doesn't name (from a newer save, or an `i32` conversion)
            // reads as the number, as `ToString` on any other number does.
            let text = desc
                .name_of(value)
                .map_or_else(|| value.to_string(), str::to_owned);
            Ok(vec![Value::String(text.into())])
        }
        EnumOp::FromString => {
            let text = src
                .as_str()
                .ok_or_else(|| format!("text was expected, not a {}", src.kind_name()))?;
            let found = desc.values.iter().find(|(name, _)| name == text);
            let first = desc.values.first().map_or(0, |(_, v)| *v);
            Ok(vec![
                Value::Enum(found.map_or(first, |(_, v)| *v)),
                Value::Bool(found.is_some()),
            ])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn structs_round_trip_and_set_members_changes_a_copy() {
        let all = names(&["Health", "Name"]);
        let made = struct_op(
            StructOp::Make,
            &all,
            &[Value::I32(7), Value::String("ada".into())],
        )
        .unwrap();
        let broken = struct_op(StructOp::Break, &all, &made).unwrap();
        assert_eq!(broken, vec![Value::I32(7), Value::String("ada".into())]);
        let changed = struct_op(
            StructOp::SetMembers,
            &names(&["Health"]),
            &[made[0].clone(), Value::I32(3)],
        )
        .unwrap();
        assert_eq!(
            struct_op(StructOp::Break, &all, &changed).unwrap(),
            vec![Value::I32(3), Value::String("ada".into())]
        );
        assert_eq!(
            struct_op(StructOp::Break, &all, &made).unwrap()[0],
            Value::I32(7),
            "the original is unchanged"
        );
        assert!(struct_op(StructOp::Break, &names(&["Nope"]), &made).is_err());
        assert!(struct_op(StructOp::Break, &all, &[Value::I32(1)]).is_err());
    }

    #[test]
    fn enums_name_their_values_and_read_them_back() {
        let desc = EnumDesc {
            name: "Mode".into(),
            values: vec![("Open".into(), 2), ("Shut".into(), 5)],
        };
        for (name, value) in &desc.values {
            let text = enum_op(EnumOp::ToString, &desc, &Value::Enum(*value)).unwrap();
            assert_eq!(text, vec![Value::String(name.as_str().into())]);
            assert_eq!(
                enum_op(EnumOp::FromString, &desc, &text[0]).unwrap(),
                vec![Value::Enum(*value), Value::Bool(true)]
            );
        }
        assert_eq!(
            enum_op(EnumOp::ToString, &desc, &Value::Enum(9)).unwrap(),
            vec![Value::String("9".into())]
        );
        assert_eq!(
            enum_op(EnumOp::FromString, &desc, &Value::String("open".into())).unwrap(),
            vec![Value::Enum(2), Value::Bool(false)],
            "names match exactly"
        );
    }
}
