//! Checks that need the node registry: nodes resolve and sit where they may, pin values fit
//! their pins, and links join an output to an input of the same sort. Whether connected value
//! types are compatible (and which conversions apply) is the compiler's job.

use std::collections::{BTreeMap, BTreeSet};

use ackee_reflect::{FunctionFlags, TypeDesc};

use super::{
    EventOp, GraphContext, NodeDef, NodeKind, NodeOp, NodeRegistry, PinDef, PinDir, PinKind,
    ResolveError, animation, custom_events,
};
use crate::asset::{GraphAsset, GraphBody, GraphKind, NodeId, literal_value};
use crate::diagnostic::{Diagnostic, Location, Section};

impl GraphAsset {
    /// Resolves every node against `registry` and checks pins and links. Nodes the registry
    /// doesn't know are warnings (and their links aren't checked); everything else wrong is an
    /// error.
    pub fn check_nodes(&self, registry: &NodeRegistry) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let mut lifecycle: BTreeMap<String, (Section, NodeId)> = BTreeMap::new();
        for (section, body) in self.bodies() {
            let ctx = GraphContext::new(self, &section);
            let mut defs: BTreeMap<NodeId, NodeDef> = BTreeMap::new();
            let mut entries = 0;
            for node in body.nodes() {
                let here = || Location::section(section.clone()).node(node.id);
                let def = match registry.resolve(node, &ctx) {
                    Ok(def) => def,
                    Err(ResolveError::Unknown) => {
                        out.push(Diagnostic::warning(
                            here(),
                            format!("unknown node `{}`; it is kept but does nothing", node.key),
                        ));
                        continue;
                    }
                    Err(ResolveError::Invalid(message)) => {
                        out.push(Diagnostic::error(here(), message));
                        continue;
                    }
                };
                if let Some(message) = placement(self, &ctx, &def) {
                    out.push(Diagnostic::error(here(), message));
                }
                if matches!(def.op, NodeOp::FunctionEntry | NodeOp::MacroEntry) {
                    entries += 1;
                }
                if let NodeOp::Event(op) = &def.op {
                    let name = match op {
                        EventOp::BeginPlay => Some("BeginPlay".to_owned()),
                        EventOp::Tick => Some("Tick".to_owned()),
                        EventOp::FixedTick => Some("FixedTick".to_owned()),
                        EventOp::EndPlay => Some("EndPlay".to_owned()),
                        EventOp::Evaluate => Some("Evaluate".to_owned()),
                        EventOp::Custom(name) => Some(format!("custom event `{name}`")),
                        EventOp::RepNotify(name) => Some(format!("RepNotify of `{name}`")),
                        _ => None,
                    };
                    if let Some(name) = name
                        && let Some((first_section, first)) =
                            lifecycle.insert(name.clone(), (section.clone(), node.id))
                    {
                        out.push(Diagnostic::error(
                            here(),
                            format!(
                                "{name} is already handled ({})",
                                Location::section(first_section).node(first)
                            ),
                        ));
                    }
                }
                for name in &node.split_inputs {
                    match def.pin_at(name, PinDir::In).map(|p| &p.kind) {
                        Some(PinKind::Value(TypeDesc::Struct(_))) => {}
                        _ => out.push(Diagnostic::error(
                            here().pin(name.clone()),
                            format!("`{}` has no struct input `{name}` to split", def.title),
                        )),
                    }
                }
                for (pin, literal) in &node.pins {
                    let there = || here().pin(pin.clone());
                    if node.split_inputs.contains(pin) {
                        out.push(Diagnostic::warning(
                            there(),
                            "the input is split, so its fields' values are used and this one is ignored",
                        ));
                        continue;
                    }
                    // A field of a split struct input takes a value of the field's type.
                    if let Some((_, _, ty)) = def.split_input(pin).filter(|_| {
                        pin.split_once('.')
                            .is_some_and(|(whole, _)| node.split_inputs.contains(whole))
                    }) {
                        if literal_value(Some(literal), &ty).is_none() {
                            out.push(Diagnostic::error(
                                there(),
                                format!("the value is not of type `{ty}`"),
                            ));
                        }
                        continue;
                    }
                    match def.pin_at(pin, PinDir::In) {
                        Some(p) => match &p.kind {
                            PinKind::Exec => out
                                .push(Diagnostic::error(there(), "an execution pin has no value")),
                            PinKind::Pose => out.push(Diagnostic::error(
                                there(),
                                "a pose pin has no value: leave it for the rest pose",
                            )),
                            PinKind::Value(ty) => {
                                if literal_value(Some(literal), ty).is_none() {
                                    out.push(Diagnostic::error(
                                        there(),
                                        format!("the value is not of type `{ty}`"),
                                    ));
                                }
                            }
                            // Checked once the compiler knows the wildcard's type.
                            PinKind::Wildcard(_) => {}
                        },
                        _ => out.push(Diagnostic::warning(
                            there(),
                            format!("`{}` has no input `{pin}`; the value is ignored", def.title),
                        )),
                    }
                }
                defs.insert(node.id, def);
            }
            if entries > 1 {
                out.push(Diagnostic::error(
                    Location::section(section.clone()),
                    "there is more than one entry node",
                ));
            }
            check_links(&section, body, &defs, &mut out);
        }
        for event in custom_events(self) {
            if event.rpc.is_some() && self.kind == GraphKind::Component {
                for (param, ty) in &event.params {
                    if let Ok(resolved) = registry.resolve_type(ty)
                        && matches!(
                            resolved,
                            ackee_reflect::TypeDesc::Mat4
                                | ackee_reflect::TypeDesc::Struct(_)
                                | ackee_reflect::TypeDesc::Array(_)
                                | ackee_reflect::TypeDesc::FixedArray(..)
                        )
                    {
                        out.push(Diagnostic::error(
                            Location::asset(),
                            format!(
                                "the RPC event `{}` can't send `{param}`: RPC arguments can't be {resolved}",
                                event.name
                            ),
                        ));
                    }
                }
            }
            if self.function(&event.name).is_some() {
                out.push(Diagnostic::error(
                    Location::section(Section::Function(event.name.clone())),
                    format!("a custom event is also named `{}`", event.name),
                ));
            }
        }
        if self.is_animation() {
            self.check_animation_nodes(registry, &mut out);
        }
        out
    }

    /// An animation graph has one Output Pose node, and its State Machine nodes name machines
    /// it has.
    fn check_animation_nodes(&self, registry: &NodeRegistry, out: &mut Vec<Diagnostic>) {
        let mut outputs = 0;
        for (section, body) in self.bodies() {
            let ctx = GraphContext::new(self, &section);
            for node in body.nodes() {
                let Ok(def) = registry.resolve(node, &ctx) else {
                    continue;
                };
                let NodeOp::Anim(op) = &def.op else { continue };
                if op.native == animation::OUTPUT_NATIVE {
                    outputs += 1;
                }
                if let Some(machine) = &op.machine
                    && self.state_machine(machine).is_none()
                {
                    out.push(Diagnostic::error(
                        Location::section(section.clone()).node(node.id),
                        format!("this graph has no state machine `{machine}`"),
                    ));
                }
            }
        }
        if outputs != 1 {
            out.push(Diagnostic::error(
                Location::asset(),
                format!("an animation graph has exactly one Output Pose node, not {outputs}"),
            ));
        }
    }
}

/// Whether a node may sit in an animation graph at all. An animation graph reads parameters
/// and produces a pose, deterministically, so nothing that waits, talks to entities or sends
/// a message over the network belongs in one.
pub(super) fn allowed_in_animation(def: &NodeDef) -> bool {
    if def.key.starts_with("native.") {
        return false;
    }
    match &def.op {
        NodeOp::Event(op) => *op == EventOp::Evaluate,
        NodeOp::Latent(_)
        | NodeOp::SetVariable(_)
        | NodeOp::CallRpc { .. }
        | NodeOp::CallComponent { .. }
        | NodeOp::GetField { .. }
        | NodeOp::SetField { .. }
        | NodeOp::Net(_)
        | NodeOp::CallNative(_) => false,
        _ => true,
    }
}

/// Why a node can't be where it is, if it can't.
fn placement(asset: &GraphAsset, ctx: &GraphContext<'_>, def: &NodeDef) -> Option<String> {
    let is_component = asset.kind == GraphKind::Component;
    if asset.is_animation() && !allowed_in_animation(def) {
        return Some(match &def.op {
            NodeOp::SetVariable(name) => format!(
                "`{name}` is a parameter of the animation graph: the engine sets it, the graph \
                 reads it"
            ),
            NodeOp::Event(_) => {
                "an animation graph has one event, Evaluate, and no others".to_owned()
            }
            NodeOp::Latent(_) => {
                "an animation graph is evaluated in one tick: latent nodes can't wait in one"
                    .to_owned()
            }
            _ => format!(
                "`{}` doesn't belong in an animation graph, which only reads parameters and \
                 builds a pose",
                def.title
            ),
        });
    }
    match &def.op {
        NodeOp::Anim(_) | NodeOp::RestPose if !asset.is_animation() => {
            Some("pose nodes belong in animation graphs".into())
        }
        NodeOp::Event(_) if !ctx.in_event_graph() => Some("events belong in event graphs".into()),
        NodeOp::Latent(_) if matches!(ctx.section, Section::Function(_)) => {
            Some("functions run to completion: latent nodes belong in event graphs".into())
        }
        NodeOp::GetVariable(_) | NodeOp::SetVariable(_) | NodeOp::Event(_)
            if !is_component && !asset.is_animation() =>
        {
            Some("only components have variables and events".into())
        }
        NodeOp::SetVariable(_) | NodeOp::SetLocal(_) | NodeOp::SetField { .. }
            if ctx
                .function()
                .is_some_and(|f| f.function_flags().contains(FunctionFlags::PURE)) =>
        {
            Some("a pure function can't change state".into())
        }
        _ if def.kind == NodeKind::Impure
            && ctx
                .function()
                .is_some_and(|f| f.function_flags().contains(FunctionFlags::PURE))
            && !matches!(def.op, NodeOp::FunctionReturn | NodeOp::Flow(_)) =>
        {
            Some("a pure function calls only pure nodes".into())
        }
        _ => None,
    }
}

fn check_links(
    section: &Section,
    body: &dyn GraphBody,
    defs: &BTreeMap<NodeId, NodeDef>,
    out: &mut Vec<Diagnostic>,
) {
    let mut value_inputs = BTreeSet::new();
    let mut exec_outputs = BTreeSet::new();
    for link in body.links() {
        // Unknown nodes (or ones missing entirely, reported by `validate`) aren't checked.
        let (Some(from_def), Some(to_def)) =
            (defs.get(&link.from.node()), defs.get(&link.to.node()))
        else {
            continue;
        };
        let at = |end: &crate::PinRef| {
            Location::section(section.clone())
                .node(end.node())
                .pin(end.pin())
        };
        let from_exec = match from_def.pin_at(link.from.pin(), PinDir::Out) {
            Some(pin) => pin.kind.is_exec(),
            // One field of a struct output, split.
            None if from_def.split_output(link.from.pin()).is_some() => false,
            None if from_def.pin_at(link.from.pin(), PinDir::In).is_some() => {
                out.push(Diagnostic::error(
                    at(&link.from),
                    "a link starts at an input pin",
                ));
                continue;
            }
            None => {
                out.push(Diagnostic::error(
                    at(&link.from),
                    format!("`{}` has no pin `{}`", from_def.title, link.from.pin()),
                ));
                continue;
            }
        };
        let to_node = body.node(link.to.node());
        let split_inputs = to_node.map(|n| &n.split_inputs);
        if split_inputs.is_some_and(|split| split.contains(link.to.pin())) {
            out.push(Diagnostic::error(
                at(&link.to),
                format!(
                    "`{}` is split: wire its fields (`{}.<field>`) instead",
                    link.to.pin(),
                    link.to.pin()
                ),
            ));
            continue;
        }
        // One field of a split struct input.
        let field_pin = to_def
            .split_input(link.to.pin())
            .filter(|_| {
                link.to.pin().split_once('.').is_some_and(|(whole, _)| {
                    split_inputs.is_some_and(|split| split.contains(whole))
                })
            })
            .map(|(_, _, ty)| PinDef::input(link.to.pin(), ty));
        let to = match to_def
            .pin_at(link.to.pin(), PinDir::In)
            .or(field_pin.as_ref())
        {
            Some(pin) => pin,
            None if to_def.pin_at(link.to.pin(), PinDir::Out).is_some() => {
                out.push(Diagnostic::error(
                    at(&link.to),
                    "a link ends at an output pin",
                ));
                continue;
            }
            None => {
                out.push(Diagnostic::error(
                    at(&link.to),
                    format!("`{}` has no pin `{}`", to_def.title, link.to.pin()),
                ));
                continue;
            }
        };
        if from_exec != to.kind.is_exec() {
            out.push(Diagnostic::error(
                at(&link.to),
                "a link joins an execution pin to a value pin",
            ));
            continue;
        }
        if to.kind.is_exec() {
            if !exec_outputs.insert((link.from.node(), link.from.pin().to_owned())) {
                out.push(Diagnostic::error(
                    at(&link.from),
                    "an execution output leads to one place (use a Sequence)",
                ));
            }
        } else if !value_inputs.insert((link.to.node(), link.to.pin().to_owned())) {
            out.push(Diagnostic::error(
                at(&link.to),
                "a value input takes one link",
            ));
        }
    }
}
