//! Struct and enum nodes (Phase 37b), for every reflected struct and enum the registry knows:
//! `struct.Make.<Type>`, `struct.Break.<Type>`, `struct.SetMembers.<Type>`,
//! `enum.ToString.<Type>` and `enum.FromString.<Type>`. `flow.ForEachEnum.<Type>` is a flow
//! node and lives with the others in `builtins`.
//!
//! A struct is a value, as an array is: Set Members answers a changed copy, so writing it back
//! to a variable is a `self.set` after it. A struct output can also be split where it is
//! linked from (`Result.Health`), which reads one field without a Break node.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_reflect::{EnumDesc, PropertyValue, StructDesc, TypeDesc};

use super::{NodeDef, NodeKind, NodeOp, NodeRegistry, PinDef, PropertyLiteral, ResolveError};

/// What a struct node does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StructOp {
    /// Every field in, the struct out.
    Make,
    /// The struct in, every field out.
    Break,
    /// The struct and the chosen fields in, the changed struct out.
    SetMembers,
}

/// What an enum node does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnumOp {
    /// A value's name (its number, for a value the enum doesn't name).
    ToString,
    /// The value a name names, and whether one does.
    FromString,
}

fn struct_type(registry: &NodeRegistry, name: &str) -> Result<Arc<StructDesc>, ResolveError> {
    match registry.named_type(name) {
        // A graph function's outputs are a struct only to the reflection description.
        Some(TypeDesc::Struct(desc)) if !desc.name.ends_with(".Outputs") => Ok(desc),
        _ => Err(ResolveError::Unknown),
    }
}

pub(super) fn enum_type(
    registry: &NodeRegistry,
    name: &str,
) -> Result<Arc<EnumDesc>, ResolveError> {
    match registry.named_type(name) {
        Some(TypeDesc::Enum(desc)) => Ok(desc),
        _ => Err(ResolveError::Unknown),
    }
}

fn field_input(name: &str, ty: &TypeDesc) -> PinDef {
    PinDef::input(name, ty.clone()).with_default(PropertyValue::default_for(ty))
}

/// The fields `struct.SetMembers` changes: its `members` setting, a list of field names (every
/// field when it is missing).
fn members(
    desc: &StructDesc,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<Vec<String>, ResolveError> {
    let Some(setting) = settings.get("members") else {
        return Ok(desc.fields.iter().map(|f| f.name.clone()).collect());
    };
    let PropertyLiteral::List(items) = setting else {
        return Err(super::invalid("`members` is a list of field names"));
    };
    let mut chosen = Vec::new();
    for item in items {
        let PropertyLiteral::Text(name) = item else {
            return Err(super::invalid("`members` is a list of field names"));
        };
        if !desc.fields.iter().any(|f| &f.name == name) {
            return Err(super::invalid(format!(
                "`{}` has no field `{name}`",
                desc.name
            )));
        }
        if chosen.contains(name) {
            return Err(super::invalid(format!(
                "the field `{name}` is listed twice"
            )));
        }
        chosen.push(name.clone());
    }
    // In declaration order, whatever order the setting lists them in.
    chosen.sort_by_key(|name| desc.fields.iter().position(|f| &f.name == name));
    Ok(chosen)
}

/// A Make node for a struct, whatever registry it came from: what the compiler puts in front of
/// a split struct input (Phase 38c).
pub(crate) fn make_node(desc: &Arc<StructDesc>) -> NodeDef {
    let ty = TypeDesc::Struct(desc.clone());
    let mut pins: Vec<PinDef> = desc
        .fields
        .iter()
        .map(|f| field_input(&f.name, &f.ty))
        .collect();
    pins.push(PinDef::output("Result", ty));
    NodeDef {
        key: format!("struct.Make.{}", desc.name),
        title: format!("Make {}", desc.name),
        category: "Structs".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Struct {
            op: StructOp::Make,
            fields: desc.fields.iter().map(|f| f.name.clone()).collect(),
        },
    }
}

/// `struct.<Op>.<Type>`.
pub(super) fn struct_node(
    registry: &NodeRegistry,
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<NodeDef, ResolveError> {
    let (op, type_name) = rest.split_once('.').ok_or(ResolveError::Unknown)?;
    let desc = struct_type(registry, type_name)?;
    let ty = TypeDesc::Struct(desc.clone());
    let all = || {
        desc.fields
            .iter()
            .map(|f| f.name.clone())
            .collect::<Vec<_>>()
    };
    let (op, title, pins, fields) = match op {
        "Make" => {
            let mut pins: Vec<PinDef> = desc
                .fields
                .iter()
                .map(|f| field_input(&f.name, &f.ty))
                .collect();
            pins.push(PinDef::output("Result", ty.clone()));
            (StructOp::Make, format!("Make {}", desc.name), pins, all())
        }
        "Break" => {
            let mut pins = vec![field_input("Value", &ty)];
            pins.extend(
                desc.fields
                    .iter()
                    .map(|f| PinDef::output(&f.name, f.ty.clone())),
            );
            (StructOp::Break, format!("Break {}", desc.name), pins, all())
        }
        "SetMembers" => {
            let chosen = members(&desc, settings)?;
            let mut pins = vec![field_input("Value", &ty)];
            for name in &chosen {
                let field = desc
                    .fields
                    .iter()
                    .find(|f| &f.name == name)
                    .expect("checked by `members`");
                pins.push(field_input(name, &field.ty));
            }
            pins.push(PinDef::output("Result", ty.clone()));
            (
                StructOp::SetMembers,
                format!("Set Members in {}", desc.name),
                pins,
                chosen,
            )
        }
        _ => return Err(ResolveError::Unknown),
    };
    // A struct field named like a pin the node has already would make a pin name ambiguous.
    if op != StructOp::Make && fields.iter().any(|f| f == "Value" || f == "Result") {
        return Err(super::invalid(format!(
            "`{}` has a field named `Value` or `Result`, which a {op:?} node's own pin has",
            desc.name
        )));
    }
    Ok(NodeDef {
        key: format!("struct.{rest}"),
        title,
        category: "Structs".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Struct { op, fields },
    })
}

/// `enum.<Op>.<Type>`.
pub(super) fn enum_node(registry: &NodeRegistry, rest: &str) -> Result<NodeDef, ResolveError> {
    let (op, type_name) = rest.split_once('.').ok_or(ResolveError::Unknown)?;
    let desc = enum_type(registry, type_name)?;
    let ty = TypeDesc::Enum(desc.clone());
    let (op, title, pins) = match op {
        "ToString" => (
            EnumOp::ToString,
            format!("{} to String", desc.name),
            vec![
                field_input("Value", &ty),
                PinDef::output("Result", TypeDesc::String),
            ],
        ),
        "FromString" => (
            EnumOp::FromString,
            format!("{} from String", desc.name),
            vec![
                field_input("Text", &TypeDesc::String),
                PinDef::output("Result", ty.clone()),
                PinDef::output("Success", TypeDesc::Bool),
            ],
        ),
        _ => return Err(ResolveError::Unknown),
    };
    Ok(NodeDef {
        key: format!("enum.{rest}"),
        title,
        category: "Enums".to_owned(),
        tooltip: None,
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Enum { op, desc },
    })
}

/// Every struct and enum node of the registered types, for the catalog.
pub(super) fn catalog_keys(registry: &NodeRegistry) -> Vec<String> {
    let mut keys = Vec::new();
    for (name, ty) in &registry.types {
        match ty {
            TypeDesc::Struct(_) => {
                for op in ["Make", "Break", "SetMembers"] {
                    keys.push(format!("struct.{op}.{name}"));
                }
            }
            TypeDesc::Enum(_) => {
                for op in ["ToString", "FromString"] {
                    keys.push(format!("enum.{op}.{name}"));
                }
                keys.push(format!("flow.ForEachEnum.{name}"));
            }
            _ => {}
        }
    }
    keys
}
