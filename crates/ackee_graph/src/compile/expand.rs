//! Resolving a body's nodes and expanding macro instances in place.

use std::collections::{BTreeMap, BTreeSet};

use ackee_scene::format::PropertyLiteral;

use super::bytecode::Origin;
use crate::asset::{GraphAsset, GraphBody, GraphKind, Link, NodeId, PinRef};
use crate::diagnostic::{Diagnostic, Location, Section};
use crate::registry::{GraphContext, NodeDef, NodeOp, NodeRegistry};

/// How deeply macros may expand macros.
pub const MAX_MACRO_DEPTH: usize = 16;

/// How much expanding a body's macros may do: every macro body read and every node copied
/// counts. Macros that instance other macros several times each grow exponentially with
/// depth, so a file of a few kilobytes could otherwise ask for billions of nodes.
pub const MAX_EXPANSION: usize = 50_000;

#[derive(Debug, Clone)]
pub(super) struct FlatNode {
    pub def: NodeDef,
    pub pins: BTreeMap<String, PropertyLiteral>,
    pub origin: Origin,
}

/// A body with every node resolved and no macro instances left.
#[derive(Debug, Clone)]
pub(super) struct FlatBody {
    pub section: Section,
    pub nodes: BTreeMap<NodeId, FlatNode>,
    pub links: Vec<Link>,
    /// Nodes that didn't resolve (already reported); links to them lead nowhere.
    pub missing: BTreeSet<NodeId>,
}

/// Which macro is being expanded: the library (`None` for the asset's own) and the name.
type MacroRef = (Option<String>, String);

/// The macros being expanded, innermost last, and what's left of [`MAX_EXPANSION`].
struct Expansion {
    stack: Vec<MacroRef>,
    budget: usize,
}

pub(super) fn flatten(
    asset: &GraphAsset,
    section: &Section,
    body: &dyn GraphBody,
    registry: &NodeRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> FlatBody {
    let mut expansion = Expansion {
        stack: Vec::new(),
        budget: MAX_EXPANSION,
    };
    flatten_in(asset, section, body, registry, diagnostics, &mut expansion)
}

fn flatten_in(
    asset: &GraphAsset,
    section: &Section,
    body: &dyn GraphBody,
    registry: &NodeRegistry,
    diagnostics: &mut Vec<Diagnostic>,
    expansion: &mut Expansion,
) -> FlatBody {
    let ctx = GraphContext::new(asset, section);
    let mut flat = FlatBody {
        section: section.clone(),
        nodes: BTreeMap::new(),
        links: body.links().to_vec(),
        missing: BTreeSet::new(),
    };
    for node in body.nodes() {
        match registry.resolve(node, &ctx) {
            Ok(def) => {
                flat.nodes.insert(
                    node.id,
                    FlatNode {
                        def,
                        pins: node.pins.clone(),
                        origin: Origin {
                            node: node.id,
                            inner: None,
                        },
                    },
                );
            }
            Err(_) => {
                flat.missing.insert(node.id);
            }
        }
    }
    let mut next_id = body.next_id().0;
    make_split_inputs(&mut flat, body, &mut next_id);
    let instances: Vec<(NodeId, MacroRef)> = flat
        .nodes
        .iter()
        .filter_map(|(id, n)| match &n.def.op {
            NodeOp::ExpandSelfMacro(name) => Some((*id, (None, name.clone()))),
            NodeOp::ExpandMacro { library, name } => {
                Some((*id, (Some(library.clone()), name.clone())))
            }
            _ => None,
        })
        .collect();
    for (instance, macro_ref) in instances {
        let here = Location::section(section.clone()).node(instance);
        let label = match &macro_ref {
            (Some(library), name) => format!("{library}.{name}"),
            (None, name) => name.clone(),
        };
        if expansion.stack.contains(&macro_ref) || expansion.stack.len() >= MAX_MACRO_DEPTH {
            diagnostics.push(Diagnostic::error(
                here,
                format!("macro `{label}` expands itself"),
            ));
            flat.nodes.remove(&instance);
            flat.missing.insert(instance);
            continue;
        }
        let library_asset;
        let (macro_asset, def) = match &macro_ref {
            (None, name) => (asset, asset.macro_def(name)),
            (Some(library), name) => {
                library_asset = GraphAsset {
                    kind: GraphKind::MacroLibrary,
                    macros: registry
                        .library_macros(library)
                        .map(<[_]>::to_vec)
                        .unwrap_or_default(),
                    ..GraphAsset::new(GraphKind::MacroLibrary)
                };
                let def = library_asset.macros.iter().find(|m| &m.name == name);
                (&library_asset, def)
            }
        };
        let Some(def) = def else {
            flat.nodes.remove(&instance);
            flat.missing.insert(instance);
            continue;
        };
        let refuse =
            |expansion: &mut Expansion, flat: &mut FlatBody, diagnostics: &mut Vec<Diagnostic>| {
                if expansion.budget > 0 {
                    diagnostics.push(Diagnostic::error(
                        here.clone(),
                        format!(
                            "macro `{label}` makes the macros here expand to more than \
                         {MAX_EXPANSION} nodes"
                        ),
                    ));
                }
                expansion.budget = 0;
                flat.nodes.remove(&instance);
                flat.missing.insert(instance);
            };
        let cost = def.nodes().len() + 1;
        if cost > expansion.budget {
            refuse(expansion, &mut flat, diagnostics);
            continue;
        }
        expansion.budget -= cost;
        expansion.stack.push(macro_ref.clone());
        let inner = flatten_in(
            macro_asset,
            &Section::Macro(def.name.clone()),
            def,
            registry,
            diagnostics,
            expansion,
        );
        expansion.stack.pop();
        let copied = inner.nodes.len() + inner.missing.len();
        if copied > expansion.budget {
            refuse(expansion, &mut flat, diagnostics);
            continue;
        }
        expansion.budget -= copied;
        splice(&mut flat, instance, inner, &mut next_id);
    }
    flat
}

/// Puts a Make node in front of every split struct input (Phase 38c): the fields' wires and
/// values go to it, and its result to the input, so the rest of the compiler sees an ordinary
/// struct input. The Make node answers for the node it serves in diagnostics and the debugger.
fn make_split_inputs(flat: &mut FlatBody, body: &dyn GraphBody, next_id: &mut u32) {
    for node in body.nodes() {
        for whole in &node.split_inputs {
            let Some(flat_node) = flat.nodes.get(&node.id) else {
                continue;
            };
            let desc = match flat_node.def.pin_at(whole, crate::registry::PinDir::In) {
                Some(pin) => match &pin.kind {
                    crate::registry::PinKind::Value(ackee_reflect::TypeDesc::Struct(desc)) => {
                        desc.clone()
                    }
                    _ => continue,
                },
                None => continue,
            };
            let origin = flat_node.origin;
            let make = fresh_id(flat, next_id);
            let prefix = format!("{whole}.");
            let owner = flat.nodes.get_mut(&node.id).expect("looked up above");
            owner.pins.remove(whole);
            let fields: BTreeMap<String, PropertyLiteral> = owner
                .pins
                .iter()
                .filter_map(|(pin, value)| {
                    let field = pin.strip_prefix(&prefix)?;
                    Some((field.to_owned(), value.clone()))
                })
                .collect();
            owner.pins.retain(|pin, _| !pin.starts_with(&prefix));
            flat.nodes.insert(
                make,
                FlatNode {
                    def: crate::registry::make_node(&desc),
                    pins: fields,
                    origin,
                },
            );
            for link in &mut flat.links {
                if link.to.node() == node.id
                    && let Some(field) = link.to.pin().strip_prefix(&prefix)
                {
                    link.to = PinRef::new(make, field);
                }
            }
            flat.links
                .retain(|l| !(l.to.node() == node.id && l.to.pin() == whole));
            flat.links.push(Link::new(
                PinRef::new(make, "Result"),
                PinRef::new(node.id, whole),
            ));
        }
    }
}

/// An id from `next` on that no node of the body has, wrapping past `u32::MAX`. The
/// expansion budget keeps bodies far smaller than the id space.
fn fresh_id(flat: &FlatBody, next: &mut u32) -> NodeId {
    loop {
        let id = NodeId(*next);
        *next = next.checked_add(1).unwrap_or(1);
        if id.0 != 0 && !flat.nodes.contains_key(&id) && !flat.missing.contains(&id) {
            return id;
        }
    }
}

/// Replaces macro instance `instance` with the nodes of its expanded body, joining the
/// instance's links to the body's entry and exit tunnels.
fn splice(flat: &mut FlatBody, instance: NodeId, inner: FlatBody, next_id: &mut u32) {
    let instance_pins = flat
        .nodes
        .remove(&instance)
        .map(|n| n.pins)
        .unwrap_or_default();
    let is_tunnel = |op: &NodeOp, entry: bool| {
        if entry {
            matches!(op, NodeOp::MacroEntry)
        } else {
            matches!(op, NodeOp::MacroExit)
        }
    };
    let entries: BTreeSet<NodeId> = inner
        .nodes
        .iter()
        .filter(|(_, n)| is_tunnel(&n.def.op, true))
        .map(|(id, _)| *id)
        .collect();
    let exits: BTreeSet<NodeId> = inner
        .nodes
        .iter()
        .filter(|(_, n)| is_tunnel(&n.def.op, false))
        .map(|(id, _)| *id)
        .collect();

    // Fresh ids for the macro's own nodes.
    let mut ids = BTreeMap::new();
    for (id, node) in &inner.nodes {
        if entries.contains(id) || exits.contains(id) {
            continue;
        }
        let fresh = fresh_id(flat, next_id);
        ids.insert(*id, fresh);
        flat.nodes.insert(
            fresh,
            FlatNode {
                def: node.def.clone(),
                pins: node.pins.clone(),
                origin: Origin {
                    node: instance,
                    inner: Some(node.origin.node),
                },
            },
        );
    }
    for id in &inner.missing {
        let fresh = fresh_id(flat, next_id);
        ids.insert(*id, fresh);
        flat.missing.insert(fresh);
    }
    let remap = |end: &PinRef| ids.get(&end.node()).map(|id| PinRef::new(*id, end.pin()));

    let (outer, rest): (Vec<Link>, Vec<Link>) = flat
        .links
        .drain(..)
        .partition(|l| l.from.node() == instance || l.to.node() == instance);
    flat.links = rest;
    let outer_in = |pin: &str| -> Vec<PinRef> {
        outer
            .iter()
            .filter(|l| l.to.node() == instance && l.to.pin() == pin)
            .map(|l| l.from.clone())
            .collect()
    };
    let outer_out = |pin: &str| -> Vec<PinRef> {
        outer
            .iter()
            .filter(|l| l.from.node() == instance && l.from.pin() == pin)
            .map(|l| l.to.clone())
            .collect()
    };

    // Inner destinations of each entry pin, with exits resolved to the outer destinations.
    let mut entry_targets: BTreeMap<String, Vec<PinRef>> = BTreeMap::new();
    // Inner sources that reach each exit pin.
    let mut exit_sources: BTreeMap<String, Vec<PinRef>> = BTreeMap::new();
    for link in &inner.links {
        let from_entry = entries.contains(&link.from.node());
        let to_exit = exits.contains(&link.to.node());
        match (from_entry, to_exit) {
            (true, true) => entry_targets
                .entry(link.from.pin().to_owned())
                .or_default()
                .extend(outer_out(link.to.pin())),
            (true, false) => {
                if let Some(to) = remap(&link.to) {
                    entry_targets
                        .entry(link.from.pin().to_owned())
                        .or_default()
                        .push(to);
                }
            }
            (false, true) => {
                if let Some(from) = remap(&link.from) {
                    exit_sources
                        .entry(link.to.pin().to_owned())
                        .or_default()
                        .push(from);
                }
            }
            (false, false) => {
                if let (Some(from), Some(to)) = (remap(&link.from), remap(&link.to)) {
                    flat.links.push(Link::new(from, to));
                }
            }
        }
    }
    for (pin, targets) in &entry_targets {
        let sources = outer_in(pin);
        if sources.is_empty() {
            // An unconnected macro input: its value on the instance goes to every use.
            if let Some(literal) = instance_pins.get(pin) {
                for target in targets {
                    if let Some(node) = flat.nodes.get_mut(&target.node()) {
                        node.pins.insert(target.pin().to_owned(), literal.clone());
                    }
                }
            }
        }
        for source in &sources {
            for target in targets {
                flat.links.push(Link::new(source.clone(), target.clone()));
            }
        }
    }
    for (pin, sources) in &exit_sources {
        for target in outer_out(pin) {
            for source in sources {
                flat.links.push(Link::new(source.clone(), target.clone()));
            }
        }
    }
    flat.links.sort();
    flat.links.dedup();
}
