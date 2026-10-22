//! The typed intermediate representation: every pin's concrete type (wildcards inferred
//! from what they connect to), where every input's value comes from (a link, with an
//! implicit conversion if needed, or a constant), and where every execution output leads.

use std::collections::BTreeMap;

use ackee_reflect::{PropertyType, PropertyValue, TypeDesc};

use super::bytecode::Origin;
use super::expand::FlatBody;
use crate::asset::{NodeId, literal_value};
use crate::diagnostic::{Diagnostic, Location, Section};
use crate::registry::{Accepts, NodeDef, Part, PinDir, PinKind, Wildcard};

/// Whether a value of type `from` may feed an input of type `to` through an implicit
/// conversion: integer widening, integers and `f32` to wider floats, asset paths to text,
/// and enums to their `i32` values.
pub fn implicit_conversion(from: &TypeDesc, to: &TypeDesc) -> bool {
    use TypeDesc as T;
    matches!(
        (from, to),
        (T::I32, T::I64 | T::F32 | T::F64)
            | (T::U32, T::U64 | T::I64 | T::F32 | T::F64)
            | (T::I64 | T::U64, T::F64)
            | (T::F32, T::F64)
            | (T::Asset, T::String)
            | (T::Enum(_), T::I32)
    )
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Input {
    /// An output pin of another node, converted from `from` to `to` if `convert` is set.
    /// `field` names one field of a struct output split where it is linked from.
    Link {
        node: NodeId,
        pin: usize,
        field: Option<String>,
        convert: Option<(PropertyType, PropertyType)>,
    },
    Const(PropertyValue),
    /// Nothing: not a value input, or a type that couldn't be inferred.
    None,
}

#[derive(Debug, Clone)]
pub(super) struct TypedNode {
    pub def: NodeDef,
    pub origin: Origin,
    /// Per pin: its value type (`None` for execution pins and uninferred wildcards).
    pub types: Vec<Option<TypeDesc>>,
    /// Per pin: where an input's value comes from.
    pub inputs: Vec<Input>,
    /// Per pin: where an execution output leads (node, pin index).
    pub next: Vec<Option<(NodeId, usize)>>,
}

impl TypedNode {
    pub fn pin_index(&self, name: &str, dir: PinDir) -> usize {
        self.def
            .pin_index(name, dir)
            .unwrap_or_else(|| panic!("`{}` has a {dir:?} pin `{name}`", self.def.key))
    }
}

#[derive(Debug, Clone)]
pub(super) struct TypedBody {
    pub section: Section,
    pub nodes: BTreeMap<NodeId, TypedNode>,
}

fn accepts(w: &Wildcard, ty: &TypeDesc) -> bool {
    match w.accepts {
        Accepts::Any => true,
        Accepts::Enum => matches!(ty, TypeDesc::Enum(_)),
        Accepts::Map => matches!(ty, TypeDesc::Struct(d) if d.name.starts_with("map<")),
        Accepts::Set => matches!(ty, TypeDesc::Struct(d) if d.name.starts_with("set<")),
        Accepts::Blendable => matches!(
            ty,
            TypeDesc::F32
                | TypeDesc::F64
                | TypeDesc::Vec2
                | TypeDesc::Vec3
                | TypeDesc::Vec4
                | TypeDesc::Color
                | TypeDesc::Quat
        ),
    }
}

pub(super) fn type_body(flat: FlatBody, diagnostics: &mut Vec<Diagnostic>) -> TypedBody {
    let section = flat.section.clone();
    let at = |node: NodeId, pin: Option<&str>, origin: Option<Origin>| {
        let origin = origin.unwrap_or(Origin { node, inner: None });
        let mut location = Location::section(section.clone()).node(origin.node);
        if let Some(pin) = pin {
            location = location.pin(pin);
        }
        location
    };
    let origin_of = |id: NodeId| flat.nodes.get(&id).map(|n| n.origin);
    let inner_note = |id: NodeId| match origin_of(id).and_then(|o| o.inner) {
        Some(inner) => format!(" (node {inner} inside the macro)"),
        None => String::new(),
    };

    // Wildcard groups, inferred from links until nothing changes.
    let mut groups: BTreeMap<(NodeId, u8), TypeDesc> = BTreeMap::new();
    let pin_of = |id: NodeId, name: &str, dir: PinDir| -> Option<(usize, PinKind)> {
        let node = flat.nodes.get(&id)?;
        let index = node.def.pin_index(name, dir)?;
        Some((index, node.def.pins[index].kind.clone()))
    };
    // An output, or one field of a struct output split as `Pin.Field`.
    let out_of = |id: NodeId, name: &str| -> Option<(usize, PinKind, Option<String>)> {
        if let Some((index, kind)) = pin_of(id, name, PinDir::Out) {
            return Some((index, kind, None));
        }
        let (index, field, ty) = flat.nodes.get(&id)?.def.split_output(name)?;
        Some((index, PinKind::Value(ty), Some(field.to_owned())))
    };
    let type_of = |groups: &BTreeMap<(NodeId, u8), TypeDesc>, id: NodeId, kind: &PinKind| match kind
    {
        // A pose has no reflected type, so nothing infers one from it and a wildcard next to
        // one stays undecided, which the link check below reports as the mismatch it is.
        PinKind::Exec | PinKind::Pose => None,
        PinKind::Value(ty) => Some(ty.clone()),
        PinKind::Wildcard(w) => groups.get(&(id, w.group)).and_then(|t| {
            // A key or value pin carries that field of the group's map or set entry.
            let t = match (w.part, t) {
                (Part::Whole, t) => t.clone(),
                (part, TypeDesc::Struct(entry)) => entry
                    .fields
                    .iter()
                    .find(|f| f.name == if part == Part::Key { "Key" } else { "Value" })?
                    .ty
                    .clone(),
                _ => return None,
            };
            Some(if w.array {
                TypeDesc::Array(Box::new(t))
            } else {
                t
            })
        }),
    };
    // Inputs decide first: a wildcard takes the type of what feeds it. Only wildcards still
    // undecided then take the type of what they feed.
    let mut conflicts: Vec<(NodeId, String, String)> = Vec::new();
    for from_consumers in [false, true] {
        let mut changed = true;
        while changed {
            changed = false;
            for link in &flat.links {
                let (Some((_, from_kind, _)), Some((_, to_kind))) = (
                    out_of(link.from.node(), link.from.pin()),
                    pin_of(link.to.node(), link.to.pin(), PinDir::In),
                ) else {
                    continue;
                };
                let ends = [
                    (link.from.node(), &from_kind, link.to.node(), &to_kind),
                    (link.to.node(), &to_kind, link.from.node(), &from_kind),
                ];
                for (end, (id, kind, other_id, other_kind)) in ends.into_iter().enumerate() {
                    if end == 0 && !from_consumers {
                        continue;
                    }
                    let PinKind::Wildcard(w) = kind else { continue };
                    if w.part != Part::Whole || groups.contains_key(&(id, w.group)) {
                        continue;
                    }
                    let Some(other) = type_of(&groups, other_id, other_kind) else {
                        continue;
                    };
                    let element = if w.array {
                        match other {
                            TypeDesc::Array(e) | TypeDesc::FixedArray(e, _) => *e,
                            other => {
                                conflicts.push((
                                    id,
                                    link.to.pin().to_owned(),
                                    format!("expects an array, not `{other}`"),
                                ));
                                continue;
                            }
                        }
                    } else {
                        other
                    };
                    if !accepts(w, &element) {
                        conflicts.push((id, String::new(), format!("can't take a `{element}`")));
                        continue;
                    }
                    groups.insert((id, w.group), element);
                    changed = true;
                }
            }
        }
    }
    conflicts.sort();
    conflicts.dedup();
    for (id, pin, message) in conflicts {
        let pin = (!pin.is_empty()).then_some(pin.as_str());
        diagnostics.push(Diagnostic::error(
            at(id, pin, origin_of(id)),
            format!("{message}{}", inner_note(id)),
        ));
    }

    let mut nodes: BTreeMap<NodeId, TypedNode> = flat
        .nodes
        .iter()
        .map(|(id, node)| {
            let types = node
                .def
                .pins
                .iter()
                .map(|p| type_of(&groups, *id, &p.kind))
                .collect();
            (
                *id,
                TypedNode {
                    def: node.def.clone(),
                    origin: node.origin,
                    types,
                    inputs: vec![Input::None; node.def.pins.len()],
                    next: vec![None; node.def.pins.len()],
                },
            )
        })
        .collect();
    let mut consumers: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();

    for link in &flat.links {
        let (from, to) = (link.from.node(), link.to.node());
        if !flat.nodes.contains_key(&to) {
            continue;
        }
        if flat.missing.contains(&from) {
            let Some((_, kind)) = pin_of(to, link.to.pin(), PinDir::In) else {
                continue;
            };
            if !kind.is_exec() {
                diagnostics.push(Diagnostic::error(
                    at(to, Some(link.to.pin()), origin_of(to)),
                    format!(
                        "the value comes from node {from}, which is unknown{}",
                        inner_note(to)
                    ),
                ));
            }
            continue;
        }
        let (Some((from_pin, from_kind, field)), Some((to_pin, to_kind))) = (
            out_of(from, link.from.pin()),
            pin_of(to, link.to.pin(), PinDir::In),
        ) else {
            continue;
        };
        if from_kind.is_exec() && to_kind.is_exec() {
            nodes.get_mut(&from).expect("resolved").next[from_pin] = Some((to, to_pin));
            continue;
        }
        if from_kind.is_exec() || to_kind.is_exec() {
            continue;
        }
        if from_kind.is_pose() || to_kind.is_pose() {
            if from_kind.is_pose() && to_kind.is_pose() {
                nodes.get_mut(&to).expect("resolved").inputs[to_pin] = Input::Link {
                    node: from,
                    pin: from_pin,
                    field: None,
                    convert: None,
                };
                consumers.entry(from).or_default().push(to);
            } else {
                let other = if from_kind.is_pose() {
                    &to_kind
                } else {
                    &from_kind
                };
                diagnostics.push(Diagnostic::error(
                    at(to, Some(link.to.pin()), origin_of(to)),
                    format!(
                        "a pose and a `{other}` don't connect: a pose pin takes a pose and \
                         nothing else{}",
                        inner_note(to)
                    ),
                ));
            }
            continue;
        }
        let from_ty = match (&field, &from_kind) {
            (Some(_), PinKind::Value(ty)) => Some(ty.clone()),
            _ => nodes[&from].types[from_pin].clone(),
        };
        let to_ty = nodes[&to].types[to_pin].clone();
        let (Some(from_ty), Some(to_ty)) = (from_ty, to_ty) else {
            continue;
        };
        let convert = if from_ty == to_ty {
            None
        } else if implicit_conversion(&from_ty, &to_ty) {
            Some((from_ty.kind(), to_ty.kind()))
        } else {
            diagnostics.push(Diagnostic::error(
                at(to, Some(link.to.pin()), origin_of(to)),
                format!(
                    "a `{from_ty}` can't connect to a `{to_ty}` input{}",
                    inner_note(to)
                ),
            ));
            continue;
        };
        nodes.get_mut(&to).expect("resolved").inputs[to_pin] = Input::Link {
            node: from,
            pin: from_pin,
            field,
            convert,
        };
        consumers.entry(from).or_default().push(to);
    }

    for (id, node) in &mut nodes {
        let pins = &flat.nodes[id].pins;
        for (index, pin) in node.def.pins.iter().enumerate() {
            // An unconnected pose input is the rest pose, which is a handle rather than a
            // literal, so code generation gives it one instead of a constant.
            if pin.dir != PinDir::In || pin.kind.is_exec() || pin.kind.is_pose() {
                continue;
            }
            if matches!(node.inputs[index], Input::Link { .. }) {
                continue;
            }
            let Some(ty) = node.types[index].clone() else {
                continue;
            };
            node.inputs[index] = match pins.get(&pin.name) {
                Some(literal) => match literal_value(Some(literal), &ty) {
                    Some(value) => Input::Const(value),
                    None => {
                        diagnostics.push(Diagnostic::error(
                            at(*id, Some(&pin.name), Some(node.origin)),
                            format!("the value is not of type `{ty}`"),
                        ));
                        Input::None
                    }
                },
                None => Input::Const(
                    pin.default
                        .clone()
                        .filter(|d| d.matches(&ty))
                        .unwrap_or_else(|| PropertyValue::default_for(&ty)),
                ),
            };
        }
        // A wildcard nobody connected, on a node that has links: nothing says its type.
        let unresolved = node.def.pins.iter().enumerate().find(|(index, pin)| {
            matches!(pin.kind, PinKind::Wildcard(_)) && node.types[*index].is_none()
        });
        let linked = node.inputs.iter().any(|i| matches!(i, Input::Link { .. }))
            || node.next.iter().any(Option::is_some)
            || consumers.contains_key(id);
        if let Some((_, pin)) = unresolved
            && linked
        {
            diagnostics.push(Diagnostic::error(
                at(*id, Some(&pin.name), Some(node.origin)),
                format!(
                    "nothing connected says what type `{}` is{}",
                    pin.name,
                    match node.origin.inner {
                        Some(inner) => format!(" (node {inner} inside the macro)"),
                        None => String::new(),
                    }
                ),
            ));
        }
    }
    TypedBody { section, nodes }
}
