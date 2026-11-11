//! The graph compiler: graph asset → typed intermediate representation → register bytecode.
//!
//! [`compile`] runs in stages, stopping at the first that reports errors:
//! 1. [`GraphAsset::validate`] and [`GraphAsset::check_nodes`].
//! 2. Flattening: every node resolved against the registry, macro instances expanded in place.
//! 3. Typing: wildcard pins take the types of what they connect to, links that need one get
//!    an implicit conversion ([`implicit_conversion`]), unconnected inputs become constants.
//!    Links between types that don't convert, and wildcards nothing decides, are errors.
//! 4. Pure-node cycles are errors (nothing says which to evaluate first).
//! 5. Code generation ([`bytecode`]): one body per event graph and function. Impure nodes that
//!    never run are warnings, or errors when something reads their outputs.
//!
//! Every diagnostic points at a section, node and (where it applies) pin; nodes expanded from
//! a macro point at the macro instance and name their id inside the macro.

pub mod bytecode;
mod codegen;
mod expand;
mod typing;

use std::collections::BTreeMap;

use ackee_reflect::{FunctionFlags, PropertyValue};

pub use bytecode::{
    AnimNode, Body, BodyKind, CompiledGraph, ConstId, EventEntry, Instr, Label, LocalCall, NameId,
    Operand, Origin, PinSlot, Reg, SlotType, VariableSlot, landings,
};
pub use expand::{MAX_EXPANSION, MAX_MACRO_DEPTH};
pub use typing::implicit_conversion;

use crate::asset::{GraphAsset, GraphKind, NodeId, Param, literal_value};
use crate::diagnostic::{Diagnostic, Location, Section};
use crate::registry::{EventOp, NodeKind, NodeRegistry};
use codegen::{Codegen, Pools};
use typing::TypedBody;

/// A function's parameters as register slots, keeping poses, which have no reflected type.
fn slots(params: &[Param], registry: &NodeRegistry) -> Vec<SlotType> {
    params
        .iter()
        .filter_map(|p| match &p.ty {
            crate::types::PinType::Pose => Some(SlotType::Pose),
            other => other
                .value()
                .and_then(|ty| registry.resolve_type(ty).ok())
                .map(SlotType::Value),
        })
        .collect()
}

/// What compiling produced: the graph, if there were no errors, and every diagnostic.
#[derive(Debug, Clone)]
pub struct CompileOutput {
    pub graph: Option<CompiledGraph>,
    pub diagnostics: Vec<Diagnostic>,
}

impl CompileOutput {
    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|d| d.is_error())
    }

    pub fn warnings(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter().filter(|d| !d.is_error())
    }

    fn failed(diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            graph: None,
            diagnostics,
        }
    }
}

fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics.iter().any(Diagnostic::is_error)
}

/// Compiles a component or function library. A macro library compiles to an empty graph:
/// its macros are compiled where they are used.
pub fn compile(asset: &GraphAsset, registry: &NodeRegistry) -> CompileOutput {
    let mut diagnostics = asset.validate();
    diagnostics.extend(asset.check_nodes(registry));
    if has_errors(&diagnostics) {
        return CompileOutput::failed(diagnostics);
    }
    let mut graph = CompiledGraph::default();
    // A material graph's values are one to four floats that widen and narrow as a shading
    // language's do, which is not gameplay's typing: once its nodes resolve and its links join
    // an output to an input, it is `ackee_material`'s to compile to WGSL.
    if asset.kind == GraphKind::Material {
        return CompileOutput {
            graph: Some(graph),
            diagnostics,
        };
    }
    if asset.kind == GraphKind::Types {
        // What its declarations need from elsewhere must resolve; the registry already holds
        // its own types, but a struct may use only enums and the structs before it.
        let (_, errors) = crate::registry::declared_types(asset, &|n| {
            registry
                .named_type(n)
                .filter(|_| !asset.structs.iter().any(|s| s.name == n))
        });
        for (name, message) in errors {
            diagnostics.push(Diagnostic::error(
                Location::asset(),
                format!("`{name}`: {message}"),
            ));
        }
        let failed = has_errors(&diagnostics);
        return CompileOutput {
            graph: (!failed).then_some(graph),
            diagnostics,
        };
    }
    if asset.kind == GraphKind::MacroLibrary {
        return CompileOutput {
            graph: Some(graph),
            diagnostics,
        };
    }

    let mut pools = Pools {
        state_machines: asset.state_machines.clone(),
        ..Pools::default()
    };
    for (slot, variable) in asset.variables.iter().enumerate() {
        let here = || Location::section(Section::Variable(variable.name.clone()));
        let ty = match registry.resolve_type(&variable.ty) {
            Ok(ty) => ty,
            Err(e) => {
                diagnostics.push(Diagnostic::error(here(), e.to_string()));
                continue;
            }
        };
        let Some(default) = variable.default_value(&ty) else {
            diagnostics.push(Diagnostic::error(
                here(),
                format!("the default value is not of type `{ty}`"),
            ));
            continue;
        };
        pools.variables.insert(variable.name.clone(), slot as u16);
        graph.variables.push(VariableSlot {
            name: variable.name.clone(),
            ty,
            default,
            notify: variable.notify.clone(),
        });
    }
    // A graph with timers keeps them in a hidden variable of its own, after the asset's.
    if let Some(variable) = asset
        .variables
        .iter()
        .find(|v| v.name == crate::registry::TIMERS_VARIABLE)
    {
        diagnostics.push(Diagnostic::error(
            Location::section(Section::Variable(variable.name.clone())),
            "the name is reserved for the graph's timers",
        ));
    } else if crate::registry::uses_timers(asset) {
        pools.variables.insert(
            crate::registry::TIMERS_VARIABLE.to_owned(),
            graph.variables.len() as u16,
        );
        graph.variables.push(VariableSlot {
            name: crate::registry::TIMERS_VARIABLE.to_owned(),
            ty: crate::registry::timer_table_type(),
            default: PropertyValue::Array(Vec::new()),
            notify: None,
        });
    }
    for (index, function) in asset.functions.iter().enumerate() {
        pools.functions.insert(function.name.clone(), index as u16);
    }

    // Flatten and type every body before generating code, so events have indices.
    let mut typed: Vec<TypedBody> = Vec::new();
    for (section, body) in asset.bodies() {
        if matches!(section, Section::Macro(_)) {
            continue;
        }
        let flat = expand::flatten(asset, &section, body, registry, &mut diagnostics);
        if matches!(section, Section::Function(_)) {
            // Macros can bring latent nodes into a function; functions can't wait.
            for node in flat.nodes.values() {
                if let (crate::registry::NodeOp::Latent(_), Some(inner)) =
                    (&node.def.op, node.origin.inner)
                {
                    diagnostics.push(Diagnostic::error(
                        Location::section(section.clone()).node(node.origin.node),
                        format!(
                            "the macro waits (node {inner} inside it), but functions run to completion"
                        ),
                    ));
                }
            }
        }
        typed.push(typing::type_body(flat, &mut diagnostics));
    }
    for body in &typed {
        codegen::pure_cycles(body, &mut diagnostics);
    }
    if has_errors(&diagnostics) {
        return CompileOutput::failed(diagnostics);
    }
    // A synth graph is checked like any other (its nodes resolve, its wires join signals and
    // have no loops) and then left to `ackee_synth`, which builds it for the audio thread.
    if asset.kind == GraphKind::Synth {
        return CompileOutput {
            graph: Some(graph),
            diagnostics,
        };
    }
    let event_graphs = asset.event_graphs.len();
    let mut event_nodes: Vec<(usize, NodeId, EventOp)> = Vec::new();
    for (index, body) in typed.iter().enumerate().take(event_graphs) {
        for (id, node) in &body.nodes {
            if let Some(op) = codegen::event_op(node) {
                if let EventOp::Custom(name) = op {
                    pools
                        .custom_events
                        .insert(name.clone(), event_nodes.len() as u16);
                }
                event_nodes.push((index, *id, op.clone()));
            }
        }
    }

    let mut events: BTreeMap<usize, EventEntry> = BTreeMap::new();
    for (index, body) in typed.iter().enumerate() {
        let mut codegen = Codegen::new(&mut pools, body);
        let kind = if index < event_graphs {
            for (event_index, (_, id, op)) in event_nodes
                .iter()
                .enumerate()
                .filter(|(_, (b, _, _))| *b == index)
            {
                codegen.set_origin(body.nodes[id].origin);
                let params = codegen::entry_outputs(&mut codegen, *id);
                let entry = Label(codegen.code.len() as u32);
                let next = codegen.entry_next(*id);
                codegen.chain(next);
                events.insert(
                    event_index,
                    EventEntry {
                        op: op.clone(),
                        body: index as u16,
                        entry,
                        params,
                        node: *id,
                    },
                );
            }
            BodyKind::EventGraph
        } else {
            let function = &asset.functions[index - event_graphs];
            let entry = body
                .nodes
                .iter()
                .find(|(_, n)| matches!(n.def.op, crate::registry::NodeOp::FunctionEntry))
                .map(|(id, _)| *id);
            if let Some(id) = entry {
                codegen.set_origin(body.nodes[&id].origin);
            }
            for local in &function.locals {
                if let Ok(ty) = registry.resolve_type(&local.ty) {
                    let reg = codegen.register(ty.clone());
                    codegen.locals.insert(local.name.clone(), reg);
                    if let Some(value) = local
                        .default
                        .as_ref()
                        .and_then(|l| literal_value(Some(l), &ty))
                    {
                        codegen.emit_local_default(reg, value);
                    }
                }
            }
            let params = match entry {
                Some(id) => {
                    let params = codegen::entry_outputs(&mut codegen, id);
                    let next = codegen.entry_next(id);
                    codegen.chain(next);
                    params
                }
                None => {
                    diagnostics.push(Diagnostic::warning(
                        Location::section(body.section.clone()),
                        "the function has no entry node, so calling it does nothing",
                    ));
                    let params = slots(&function.inputs, registry)
                        .into_iter()
                        .map(|slot| codegen.register_slot(slot))
                        .collect();
                    codegen.chain(None);
                    params
                }
            };
            BodyKind::Function {
                params,
                outputs: slots(&function.outputs, registry),
                pure: function.function_flags().contains(FunctionFlags::PURE),
            }
        };
        codegen.patch();
        codegen.report_unreached(&mut diagnostics);
        if codegen.code.is_empty() {
            codegen.emit_end();
        }
        let (stops, pins) = codegen.debug_info();
        graph.bodies.push(Body {
            section: body.section.clone(),
            kind,
            registers: std::mem::take(&mut codegen.registers),
            code: std::mem::take(&mut codegen.code),
            origins: std::mem::take(&mut codegen.origins),
            stops,
            pins,
            initial: std::mem::take(&mut codegen.initial).into_iter().collect(),
            scratch: std::mem::take(&mut codegen.scratch).into_iter().collect(),
        });
    }
    if has_errors(&diagnostics) {
        return CompileOutput::failed(diagnostics);
    }
    graph.functions = asset
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.clone(), (event_graphs + i) as u16))
        .collect();
    graph.events = events.into_values().collect();
    graph.constants = pools.constants;
    graph.names = pools.names;
    graph.state_machines = asset.state_machines.clone();
    graph.anim_nodes = pools.anim_nodes;
    graph.anim_nodes.sort_by_key(|n| n.id);
    // Entries that aren't events never run on their own.
    debug_assert!(
        graph
            .events
            .iter()
            .all(|e| typed[e.body as usize].nodes[&e.node].def.kind == NodeKind::Entry)
    );
    CompileOutput {
        graph: Some(graph),
        diagnostics,
    }
}

impl GraphAsset {
    /// Compiles the asset; see [`compile`].
    pub fn compile(&self, registry: &NodeRegistry) -> CompileOutput {
        compile(self, registry)
    }
}
