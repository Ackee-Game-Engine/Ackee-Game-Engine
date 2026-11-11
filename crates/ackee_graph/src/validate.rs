//! Checks on an asset's structure that need no node registry and no loaded modules.
//!
//! [`GraphAsset::validate`] reports what makes an asset unusable whatever nodes exist:
//! names, duplicate ids, links to nodes that aren't there, flags that contradict each other,
//! defaults that don't fit their type. Whether pins exist and types connect is the
//! compiler's job, against the registry.

use std::collections::BTreeSet;

use ackee_reflect::PropertyType;

use crate::asset::{
    FunctionFlag, GraphAsset, GraphBody, GraphKind, Param, TransitionBlend, VariableFlag,
    literal_value,
};
use crate::diagnostic::{Diagnostic, Location, Section};
use crate::types::{PinType, TypeExpr, is_identifier, is_path};

/// The types an animation graph's parameters may have. The engine replicates them itself and
/// sets them every tick, so they are small values with no reflection flags.
const PARAMETER_TYPES: [PropertyType; 6] = [
    PropertyType::Bool,
    PropertyType::I32,
    PropertyType::F32,
    PropertyType::Vec2,
    PropertyType::Vec3,
    PropertyType::String,
];

impl GraphAsset {
    /// Errors and warnings about the asset's structure, in file order.
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        self.check_kind(&mut out);
        self.check_variables(&mut out);
        self.check_functions(&mut out);
        self.check_macros(&mut out);
        self.check_state_machines(&mut out);
        unique_names(
            self.event_graphs.iter().map(|g| g.name.as_str()),
            Section::EventGraph,
            "event graph",
            &mut out,
        );
        for (section, body) in self.bodies() {
            check_body(section, body, &mut out);
        }
        out
    }

    /// A warning for every node whose key `is_known` doesn't recognize. The nodes stay in
    /// the asset as they were written, so saving it loses nothing.
    pub fn unknown_keys(&self, is_known: &dyn Fn(&str) -> bool) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        for (section, body) in self.bodies() {
            for node in body.nodes() {
                if !is_known(&node.key) {
                    out.push(Diagnostic::warning(
                        Location::section(section.clone()).node(node.id),
                        format!("unknown node `{}`; it is kept but does nothing", node.key),
                    ));
                }
            }
        }
        out
    }

    fn check_kind(&self, out: &mut Vec<Diagnostic>) {
        let asset = Location::asset;
        match self.kind {
            GraphKind::Component => {}
            GraphKind::FunctionLibrary => {
                if !self.variables.is_empty() {
                    out.push(Diagnostic::error(
                        asset(),
                        "a function library has no variables",
                    ));
                }
                if !self.event_graphs.is_empty() {
                    out.push(Diagnostic::error(
                        asset(),
                        "a function library has no event graphs",
                    ));
                }
            }
            GraphKind::MacroLibrary => {
                if !self.variables.is_empty()
                    || !self.event_graphs.is_empty()
                    || !self.functions.is_empty()
                {
                    out.push(Diagnostic::error(
                        asset(),
                        "a macro library holds only macros",
                    ));
                }
            }
            GraphKind::Types => {
                if !self.variables.is_empty()
                    || !self.event_graphs.is_empty()
                    || !self.functions.is_empty()
                    || !self.macros.is_empty()
                {
                    out.push(Diagnostic::error(
                        asset(),
                        "a types asset holds only structs and enums",
                    ));
                }
                let mut names = std::collections::BTreeSet::new();
                for name in self
                    .structs
                    .iter()
                    .map(|s| &s.name)
                    .chain(self.enums.iter().map(|e| &e.name))
                {
                    if !is_identifier(name) {
                        out.push(Diagnostic::error(
                            asset(),
                            format!("`{name}` is not a valid type name"),
                        ));
                    } else if !names.insert(name.as_str()) {
                        out.push(Diagnostic::error(
                            asset(),
                            format!("the type `{name}` is declared twice"),
                        ));
                    }
                }
                for decl in &self.structs {
                    let mut fields = std::collections::BTreeSet::new();
                    if decl.fields.is_empty() {
                        out.push(Diagnostic::error(
                            asset(),
                            format!("the struct `{}` has no fields", decl.name),
                        ));
                    }
                    for field in &decl.fields {
                        if !is_identifier(&field.name) || !fields.insert(field.name.as_str()) {
                            out.push(Diagnostic::error(
                                asset(),
                                format!(
                                    "the struct `{}` has a field `{}` that is invalid or \
                                     repeated",
                                    decl.name, field.name
                                ),
                            ));
                        }
                    }
                }
                for decl in &self.enums {
                    let mut values = std::collections::BTreeSet::new();
                    if decl.values.is_empty() {
                        out.push(Diagnostic::error(
                            asset(),
                            format!("the enum `{}` has no values", decl.name),
                        ));
                    }
                    for (name, _) in &decl.values {
                        if !is_identifier(name) || !values.insert(name.as_str()) {
                            out.push(Diagnostic::error(
                                asset(),
                                format!(
                                    "the enum `{}` has a value `{name}` that is invalid or \
                                     repeated",
                                    decl.name
                                ),
                            ));
                        }
                    }
                }
            }
            GraphKind::Behaviour => {
                if !self.variables.is_empty() {
                    out.push(Diagnostic::error(
                        asset(),
                        "a behaviour graph keeps its state in the agent's blackboard, not in \
                         variables",
                    ));
                }
                if !self.event_graphs.is_empty() {
                    out.push(Diagnostic::error(
                        asset(),
                        "a behaviour graph runs its tree, not event graphs",
                    ));
                }
                for problem in crate::behaviour::check_tree(self) {
                    out.push(Diagnostic::error(asset(), problem));
                }
            }
            GraphKind::StateMachine => {
                if !self.variables.is_empty() {
                    out.push(Diagnostic::error(
                        asset(),
                        "a state graph keeps its state in the entity's blackboard, globals and \
                         components, not in variables",
                    ));
                }
                if !self.event_graphs.is_empty() {
                    out.push(Diagnostic::error(
                        asset(),
                        "a state graph runs its machine, not event graphs",
                    ));
                }
                for problem in crate::state_graph::check_machine(self) {
                    out.push(Diagnostic::error(asset(), problem));
                }
            }
            GraphKind::Material => {
                if self.event_graphs.len() != 1 {
                    out.push(Diagnostic::error(
                        asset(),
                        format!(
                            "a material graph has one graph of values, not {}",
                            self.event_graphs.len()
                        ),
                    ));
                }
                if !self.variables.is_empty()
                    || !self.functions.is_empty()
                    || !self.macros.is_empty()
                {
                    out.push(Diagnostic::error(
                        asset(),
                        "a material graph takes its values through parameter nodes, and has no \
                         variables, functions or macros",
                    ));
                }
                let nodes = || self.event_graphs.iter().flat_map(|g| &g.nodes);
                let outputs = nodes()
                    .filter(|n| {
                        crate::registry::MaterialDomain::of_output(&n.key)
                            .is_some_and(|d| d != crate::registry::MaterialDomain::Function)
                    })
                    .count();
                let function_outputs = nodes()
                    .filter(|n| n.key == "material.FunctionOutput")
                    .count();
                if outputs > 1 || (outputs == 1 && function_outputs > 0) {
                    out.push(Diagnostic::error(
                        asset(),
                        "a material graph ends in one output node (Surface, Decal, Light \
                         Function, Fog Density, Post Process or UI), or is a function with \
                         Function Outputs",
                    ));
                }
            }
            GraphKind::Synth => {
                if self.event_graphs.len() != 1 {
                    out.push(Diagnostic::error(
                        asset(),
                        format!(
                            "a synth graph has one graph of signals, not {}",
                            self.event_graphs.len()
                        ),
                    ));
                }
                if !self.variables.is_empty()
                    || !self.functions.is_empty()
                    || !self.macros.is_empty()
                {
                    out.push(Diagnostic::error(
                        asset(),
                        "a synth graph takes gameplay's values through Parameter nodes, and has \
                         no variables, functions or macros",
                    ));
                }
                let outputs = self
                    .event_graphs
                    .iter()
                    .flat_map(|g| &g.nodes)
                    .filter(|n| n.key == "synth.Output")
                    .count();
                if outputs != 1 {
                    out.push(Diagnostic::error(
                        asset(),
                        format!("a synth graph has one Output node, not {outputs}"),
                    ));
                }
            }
            GraphKind::Animation => {
                if self.event_graphs.len() != 1 {
                    out.push(Diagnostic::error(
                        asset(),
                        format!(
                            "an animation graph has one event graph, not {}",
                            self.event_graphs.len()
                        ),
                    ));
                }
                for variable in &self.variables {
                    let here = || Location::section(Section::Variable(variable.name.clone()));
                    let allowed = match &variable.ty {
                        TypeExpr::Simple(kind) => PARAMETER_TYPES.contains(kind),
                        // An enum parameter is a state the engine sets by name.
                        TypeExpr::Named(_) => true,
                        _ => false,
                    };
                    if !allowed {
                        out.push(Diagnostic::error(
                            here(),
                            format!(
                                "an animation parameter is a bool, i32, f32, vec2, vec3, string \
                                 or enum, not `{}`",
                                variable.ty
                            ),
                        ));
                    }
                    if variable.has_flag(VariableFlag::Replicated) {
                        out.push(Diagnostic::error(
                            here(),
                            "the engine replicates an animator's parameters itself",
                        ));
                    }
                }
            }
        }
        if self.tree.is_some() && self.kind != GraphKind::Behaviour {
            out.push(Diagnostic::error(
                asset(),
                "only a behaviour graph has a tree",
            ));
        }
        if self.machine.is_some() && self.kind != GraphKind::StateMachine {
            out.push(Diagnostic::error(
                asset(),
                "only a state graph has a machine",
            ));
        }
        if (!self.structs.is_empty() || !self.enums.is_empty()) && self.kind != GraphKind::Types {
            out.push(Diagnostic::error(
                asset(),
                "only a types asset declares structs and enums",
            ));
        }
        if !self.events.is_empty() && self.kind != GraphKind::Component {
            out.push(Diagnostic::error(
                asset(),
                "only a component graph declares events",
            ));
        }
        if !self.requires.is_empty() && self.kind != GraphKind::Component {
            out.push(Diagnostic::error(
                asset(),
                "only a component graph declares the components it requires",
            ));
        }
        let mut required = std::collections::BTreeSet::new();
        for name in &self.requires {
            if name.trim().is_empty() || !required.insert(name.as_str()) {
                out.push(Diagnostic::error(
                    asset(),
                    format!("the required component `{name}` is empty or named twice"),
                ));
            }
        }
        let mut events = std::collections::BTreeSet::new();
        for event in &self.events {
            if !is_identifier(&event.name) || !events.insert(event.name.as_str()) {
                out.push(Diagnostic::error(
                    asset(),
                    format!("the event `{}` is invalid or declared twice", event.name),
                ));
            }
            for param in &event.params {
                if param.ty.has_collection() {
                    out.push(Diagnostic::error(
                        asset(),
                        format!(
                            "the event `{}` has a map or set parameter, which other languages \
                             can't take",
                            event.name
                        ),
                    ));
                }
            }
        }
        if !self.state_machines.is_empty() && self.kind != GraphKind::Animation {
            out.push(Diagnostic::error(
                asset(),
                "only an animation graph has state machines",
            ));
        }
    }

    /// State machines name states and the functions that give them a pose and move between
    /// them. What those functions do is the compiler's business; that they exist and have the
    /// right shape is checked here.
    fn check_state_machines(&self, out: &mut Vec<Diagnostic>) {
        unique_names(
            self.state_machines.iter().map(|m| m.name.as_str()),
            Section::StateMachine,
            "state machine",
            out,
        );
        for machine in &self.state_machines {
            let here = || Location::section(Section::StateMachine(machine.name.clone()));
            unique_names(
                machine.states.iter().map(|s| s.name.as_str()),
                |_| Section::StateMachine(machine.name.clone()),
                "state",
                out,
            );
            if machine.state(&machine.entry).is_none() {
                out.push(Diagnostic::error(
                    here(),
                    format!(
                        "the entry state `{}` is not one of the states",
                        machine.entry
                    ),
                ));
            }
            for state in &machine.states {
                self.check_state_function(
                    &state.pose,
                    true,
                    &format!("state `{}`", state.name),
                    &here,
                    out,
                );
            }
            for transition in &machine.transitions {
                for (side, name) in [("from", &transition.from), ("to", &transition.to)] {
                    if machine.state(name).is_none() {
                        out.push(Diagnostic::error(
                            here(),
                            format!("a transition's `{side}` names `{name}`, which is not a state"),
                        ));
                    }
                }
                let what = format!("the transition {} -> {}", transition.from, transition.to);
                if transition.condition.is_empty() {
                    if !transition.automatic {
                        out.push(Diagnostic::error(
                            here(),
                            format!(
                                "{what} has no condition and isn't automatic, so it never fires"
                            ),
                        ));
                    }
                } else {
                    self.check_state_function(&transition.condition, false, &what, &here, out);
                }
                let verb = match transition.blend {
                    TransitionBlend::CrossFade => "cross-fades",
                    TransitionBlend::Inertialize => "inertializes",
                };
                if transition.duration < 0.0 || transition.duration.is_nan() {
                    out.push(Diagnostic::error(
                        here(),
                        format!(
                            "{what} {verb} over `{}` seconds, which is not a length of time",
                            transition.duration
                        ),
                    ));
                } else if transition.duration == 0.0
                    && transition.blend == TransitionBlend::Inertialize
                {
                    out.push(Diagnostic::warning(
                        here(),
                        format!(
                            "{what} inertializes over no time, which is a cut; give it a duration"
                        ),
                    ));
                }
            }
        }
    }

    /// A state's pose function or a transition's condition: no inputs, and one output of the
    /// kind the machine needs.
    fn check_state_function(
        &self,
        name: &str,
        wants_pose: bool,
        what: &str,
        here: &dyn Fn() -> Location,
        out: &mut Vec<Diagnostic>,
    ) {
        let wanted = if wants_pose { "one pose" } else { "one bool" };
        let Some(function) = self.function(name) else {
            out.push(Diagnostic::error(
                here(),
                format!("{what} names `{name}`, which is not a function of this graph"),
            ));
            return;
        };
        let fits = match function.outputs.as_slice() {
            [only] if wants_pose => only.ty.is_pose(),
            [only] => only.ty == PinType::Value(TypeExpr::Simple(PropertyType::Bool)),
            _ => false,
        };
        if !function.inputs.is_empty() || !fits {
            out.push(Diagnostic::error(
                here(),
                format!("{what} needs `{name}` to take nothing and return {wanted}"),
            ));
        }
    }

    fn check_variables(&self, out: &mut Vec<Diagnostic>) {
        unique_names(
            self.variables.iter().map(|v| v.name.as_str()),
            Section::Variable,
            "variable",
            out,
        );
        for variable in &self.variables {
            let here = || Location::section(Section::Variable(variable.name.clone()));
            if self.function(&variable.name).is_some() {
                out.push(Diagnostic::error(
                    here(),
                    format!("a function is also named `{}`", variable.name),
                ));
            }
            // Types that name enums or structs are checked when modules are loaded.
            if variable.ty.names().is_empty()
                && let Ok(ty) = variable.ty.resolve(&|_| None)
                && literal_value(variable.default.as_ref(), &ty).is_none()
            {
                out.push(Diagnostic::error(
                    here(),
                    format!("the default value is not of type `{}`", variable.ty),
                ));
            }
            // A map or set lives in the graph only (Phase 37g): reflection, saves and the
            // replication schema have no such type.
            if variable.ty.has_collection()
                && (!variable.has_flag(VariableFlag::Transient)
                    || variable.has_flag(VariableFlag::Replicated)
                    || variable.has_flag(VariableFlag::SaveGame))
            {
                out.push(Diagnostic::error(
                    here(),
                    "a map or set variable is transient and neither replicated nor saved: \
                     the graph keeps it, nothing else",
                ));
            }
            if variable.has_flag(VariableFlag::Transient)
                && variable.has_flag(VariableFlag::SaveGame)
            {
                out.push(Diagnostic::error(
                    here(),
                    "a transient variable can't be saved",
                ));
            }
            if let Some((min, max)) = variable.range
                && min > max
            {
                out.push(Diagnostic::error(
                    here(),
                    format!("the range {min}..{max} is empty"),
                ));
            }
            if let Some(q) = variable.quantization
                && (q.0 >= q.1 || !(1..=32).contains(&q.2))
            {
                out.push(Diagnostic::error(
                    here(),
                    "quantization needs min < max and 1 to 32 bits",
                ));
            }
            let conditions = [
                VariableFlag::SkipOwner,
                VariableFlag::OwnerOnly,
                VariableFlag::InitialOnly,
            ];
            if conditions.iter().any(|flag| variable.has_flag(*flag))
                && !variable.has_flag(VariableFlag::Replicated)
            {
                out.push(Diagnostic::error(
                    here(),
                    "skip_owner, owner_only and initial_only are for replicated variables",
                ));
            }
            if conditions
                .iter()
                .filter(|flag| variable.has_flag(**flag))
                .count()
                > 1
            {
                out.push(Diagnostic::warning(
                    here(),
                    "one replication condition at a time: owner_only wins, then skip_owner",
                ));
            }
            if variable.quantization.is_some() && !variable.has_flag(VariableFlag::Replicated) {
                out.push(Diagnostic::warning(
                    here(),
                    "quantization only matters for replicated variables",
                ));
            }
            if let Some(notify) = &variable.notify {
                if !variable.has_flag(VariableFlag::Replicated) {
                    out.push(Diagnostic::error(
                        here(),
                        "only replicated variables have a notify function",
                    ));
                }
                match self.function(notify) {
                    None => out.push(Diagnostic::error(
                        here(),
                        format!("no function `{notify}` to notify"),
                    )),
                    Some(function) if !function.inputs.is_empty() => {
                        out.push(Diagnostic::error(
                            here(),
                            format!("the notify function `{notify}` must take no inputs"),
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
    }

    fn check_functions(&self, out: &mut Vec<Diagnostic>) {
        unique_names(
            self.functions.iter().map(|f| f.name.as_str()),
            Section::Function,
            "function",
            out,
        );
        let poses = self.kind == GraphKind::Animation;
        for function in &self.functions {
            let here = || Location::section(Section::Function(function.name.clone()));
            check_params(
                &function.inputs,
                &function.outputs,
                false,
                poses,
                &here,
                out,
            );
            let collection = function
                .inputs
                .iter()
                .chain(&function.outputs)
                .find(|p| p.ty.value().is_some_and(TypeExpr::has_collection));
            if let Some(param) = collection {
                out.push(Diagnostic::error(
                    here(),
                    format!(
                        "`{}` is a map or set, which other languages calling the function \
                         can't pass: use a local",
                        param.name
                    ),
                ));
            }
            let rpcs = function.flags.iter().filter(|f| f.is_rpc()).count();
            if rpcs > 1 {
                out.push(Diagnostic::error(here(), "a function is one kind of RPC"));
            }
            if function.has_flag(FunctionFlag::Reliable) && rpcs == 0 {
                out.push(Diagnostic::error(here(), "only RPCs are reliable"));
            }
            if rpcs > 0 {
                if function.has_flag(FunctionFlag::Pure) {
                    out.push(Diagnostic::error(here(), "an RPC can't be pure"));
                }
                if !function.outputs.is_empty() {
                    out.push(Diagnostic::error(here(), "an RPC has no outputs"));
                }
                if self.kind != GraphKind::Component {
                    out.push(Diagnostic::error(
                        here(),
                        "only component functions can be RPCs",
                    ));
                }
            }
            let params: BTreeSet<&str> = function
                .inputs
                .iter()
                .chain(&function.outputs)
                .map(|p| p.name.as_str())
                .collect();
            let mut locals = BTreeSet::new();
            for local in &function.locals {
                if !is_identifier(&local.name) {
                    out.push(Diagnostic::error(
                        here(),
                        format!("`{}` is not a valid local variable name", local.name),
                    ));
                } else if params.contains(local.name.as_str()) {
                    out.push(Diagnostic::error(
                        here(),
                        format!("the local `{}` has the name of a parameter", local.name),
                    ));
                } else if !locals.insert(local.name.as_str()) {
                    out.push(Diagnostic::error(
                        here(),
                        format!("two locals are named `{}`", local.name),
                    ));
                }
                if local.ty.names().is_empty()
                    && let Ok(ty) = local.ty.resolve(&|_| None)
                    && literal_value(local.default.as_ref(), &ty).is_none()
                {
                    out.push(Diagnostic::error(
                        here(),
                        format!(
                            "the default of local `{}` is not of type `{}`",
                            local.name, local.ty
                        ),
                    ));
                }
            }
        }
    }

    fn check_macros(&self, out: &mut Vec<Diagnostic>) {
        unique_names(
            self.macros.iter().map(|m| m.name.as_str()),
            Section::Macro,
            "macro",
            out,
        );
        let poses = self.kind == GraphKind::Animation;
        for def in &self.macros {
            let here = || Location::section(Section::Macro(def.name.clone()));
            check_params(&def.inputs, &def.outputs, true, poses, &here, out);
        }
    }
}

/// Names must be identifiers, and unique within their kind.
fn unique_names<'a>(
    names: impl Iterator<Item = &'a str>,
    section: impl Fn(String) -> Section,
    what: &str,
    out: &mut Vec<Diagnostic>,
) {
    let mut seen = BTreeSet::new();
    for name in names {
        let here = Location::section(section(name.to_owned()));
        if !is_identifier(name) {
            out.push(Diagnostic::error(
                here,
                format!("`{name}` is not a valid {what} name"),
            ));
        } else if !seen.insert(name) {
            out.push(Diagnostic::error(
                here,
                format!("two {what}s are named `{name}`"),
            ));
        }
    }
}

/// Parameter names are identifiers and unique on each side. Functions pass values only;
/// macros may also have execution and wildcard pins. Poses pass through functions and macros
/// of an animation graph (`poses`), where a state's pose is a function returning one, and
/// nowhere else: a pose is a handle into this tick's arena, so it can't leave the animator.
fn check_params(
    inputs: &[Param],
    outputs: &[Param],
    is_macro: bool,
    poses: bool,
    here: &dyn Fn() -> Location,
    out: &mut Vec<Diagnostic>,
) {
    let what = if is_macro { "macro" } else { "function" };
    for (side, params) in [("input", inputs), ("output", outputs)] {
        let mut seen = BTreeSet::new();
        for param in params {
            if !is_identifier(&param.name) {
                out.push(Diagnostic::error(
                    here(),
                    format!("`{}` is not a valid {side} name", param.name),
                ));
            } else if !seen.insert(param.name.as_str()) {
                out.push(Diagnostic::error(
                    here(),
                    format!("two {side}s are named `{}`", param.name),
                ));
            }
            if param.ty.is_pose() {
                if !poses {
                    out.push(Diagnostic::error(
                        here(),
                        format!(
                            "the {side} `{}` is a pose, and only an animation graph's {what}s \
                             pass poses",
                            param.name
                        ),
                    ));
                }
            } else if !is_macro && !matches!(param.ty, PinType::Value(_)) {
                out.push(Diagnostic::error(
                    here(),
                    format!(
                        "the {side} `{}` of a function must be a value, not {}",
                        param.name, param.ty
                    ),
                ));
            }
        }
    }
}

fn check_body(section: Section, body: &dyn GraphBody, out: &mut Vec<Diagnostic>) {
    let here = || Location::section(section.clone());
    let mut ids = BTreeSet::new();
    for id in body
        .nodes()
        .iter()
        .map(|n| n.id)
        .chain(body.comments().iter().map(|c| c.id))
    {
        if !ids.insert(id) {
            out.push(Diagnostic::error(
                here().node(id),
                format!("two nodes or comments have the id {id}"),
            ));
        }
    }
    for node in body.nodes() {
        if !is_path(&node.key) {
            out.push(Diagnostic::error(
                here().node(node.id),
                format!("`{}` is not a node key", node.key),
            ));
        }
        for pin in node.pins.keys() {
            if pin.is_empty() {
                out.push(Diagnostic::error(here().node(node.id), "a pin has no name"));
            }
        }
    }
    let nodes: BTreeSet<_> = body.nodes().iter().map(|n| n.id).collect();
    for link in body.links() {
        for end in [&link.from, &link.to] {
            if !nodes.contains(&end.node()) {
                out.push(Diagnostic::error(
                    here().node(end.node()).pin(end.pin()),
                    format!("a link refers to node {}, which doesn't exist", end.node()),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ackee_reflect::PropertyType;
    use ackee_scene::format::PropertyLiteral;

    use super::*;
    use crate::asset::{
        Comment, EventGraph, Function, Link, Local, Macro, Node, NodeId, PinRef, QuantizationDesc,
        Variable,
    };
    use crate::types::TypeExpr;

    fn simple(kind: PropertyType) -> TypeExpr {
        TypeExpr::Simple(kind)
    }

    fn messages(asset: &GraphAsset) -> Vec<String> {
        asset.validate().iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_sound_asset_has_no_diagnostics() {
        let mut asset = GraphAsset::new(GraphKind::Component);
        let mut open = Variable::new("is_open", simple(PropertyType::Bool));
        open.flags = vec![VariableFlag::Replicated];
        open.notify = Some("OnOpen".into());
        asset.variables.push(open);
        asset.variables.push(Variable::new(
            "targets",
            TypeExpr::parse("array<Mode>").unwrap(),
        ));
        asset.functions.push(Function {
            name: "OnOpen".into(),
            ..Function::default()
        });
        asset.event_graphs.push(EventGraph {
            name: "EventGraph".into(),
            nodes: vec![
                Node::new(NodeId(1), "event.BeginPlay", [0.0, 0.0]),
                Node::new(NodeId(2), "flow.Branch", [200.0, 0.0]),
            ],
            links: vec![Link::new(
                PinRef::new(NodeId(1), "then"),
                PinRef::new(NodeId(2), "exec"),
            )],
            comments: Vec::new(),
        });
        asset.macros.push(Macro {
            name: "Twice".into(),
            inputs: vec![Param::new("In", PinType::Exec)],
            outputs: vec![Param::new("Out", PinType::Exec)],
            ..Macro::default()
        });
        assert_eq!(messages(&asset), Vec::<String>::new());
    }

    #[test]
    fn names_and_kinds_are_checked() {
        let mut asset = GraphAsset::new(GraphKind::FunctionLibrary);
        asset
            .variables
            .push(Variable::new("speed", simple(PropertyType::F32)));
        asset
            .variables
            .push(Variable::new("speed", simple(PropertyType::F32)));
        asset
            .variables
            .push(Variable::new("2fast", simple(PropertyType::F32)));
        asset.event_graphs.push(EventGraph::default());
        asset.functions.push(Function {
            name: "speed".into(),
            inputs: vec![
                Param::new("a", PinType::Exec),
                Param::new("a", simple(PropertyType::I32)),
            ],
            locals: vec![
                Local {
                    name: "a".into(),
                    ty: simple(PropertyType::I32),
                    default: None,
                },
                Local {
                    name: "b".into(),
                    ty: simple(PropertyType::I32),
                    default: Some(PropertyLiteral::Bool(true)),
                },
            ],
            ..Function::default()
        });
        assert_eq!(
            messages(&asset),
            [
                "error: asset: a function library has no variables",
                "error: asset: a function library has no event graphs",
                "error: variable `speed`: two variables are named `speed`",
                "error: variable `2fast`: `2fast` is not a valid variable name",
                "error: variable `speed`: a function is also named `speed`",
                "error: variable `speed`: a function is also named `speed`",
                "error: function `speed`: the input `a` of a function must be a value, not exec",
                "error: function `speed`: two inputs are named `a`",
                "error: function `speed`: the local `a` has the name of a parameter",
                "error: function `speed`: the default of local `b` is not of type `i32`",
                "error: event graph ``: `` is not a valid event graph name",
            ]
        );
        let mut macros = GraphAsset::new(GraphKind::MacroLibrary);
        macros.functions.push(Function {
            name: "F".into(),
            ..Function::default()
        });
        assert_eq!(
            messages(&macros),
            ["error: asset: a macro library holds only macros"]
        );
    }

    /// ABI 1.51: the replication conditions are for replicated variables, one at a time.
    #[test]
    fn replication_conditions_need_replicated_and_come_one_at_a_time() {
        let mut asset = GraphAsset::new(GraphKind::Component);
        let mut secret = Variable::new("secret", simple(PropertyType::I32));
        secret.flags = vec![VariableFlag::Replicated, VariableFlag::OwnerOnly];
        asset.variables.push(secret);
        let mut alone = Variable::new("alone", simple(PropertyType::I32));
        alone.flags = vec![VariableFlag::SkipOwner];
        asset.variables.push(alone);
        let mut both = Variable::new("both", simple(PropertyType::I32));
        both.flags = vec![
            VariableFlag::Replicated,
            VariableFlag::OwnerOnly,
            VariableFlag::InitialOnly,
        ];
        asset.variables.push(both);
        assert_eq!(
            messages(&asset),
            [
                "error: variable `alone`: skip_owner, owner_only and initial_only are for replicated variables",
                "warning: variable `both`: one replication condition at a time: owner_only wins, then skip_owner",
            ]
        );
        assert_eq!(
            VariableFlag::OwnerOnly.field_flags(),
            ackee_reflect::FieldFlags::REP_OWNER_ONLY
        );
    }

    #[test]
    fn variable_flags_and_metadata_are_checked() {
        let mut asset = GraphAsset::new(GraphKind::Component);
        let mut v = Variable::new("v", simple(PropertyType::Vec3));
        v.default = Some(PropertyLiteral::Vector(vec![1.0, 2.0]));
        v.flags = vec![VariableFlag::Transient, VariableFlag::SaveGame];
        v.range = Some((5.0, 1.0));
        v.quantization = Some(QuantizationDesc(0.0, 1.0, 40));
        v.notify = Some("Missing".into());
        asset.variables.push(v);
        let mut w = Variable::new("w", simple(PropertyType::I32));
        w.flags = vec![VariableFlag::Replicated];
        w.notify = Some("Takes".into());
        asset.variables.push(w);
        asset.functions.push(Function {
            name: "Takes".into(),
            inputs: vec![Param::new("x", simple(PropertyType::I32))],
            ..Function::default()
        });
        assert_eq!(
            messages(&asset),
            [
                "error: variable `v`: the default value is not of type `vec3`",
                "error: variable `v`: a transient variable can't be saved",
                "error: variable `v`: the range 5..1 is empty",
                "error: variable `v`: quantization needs min < max and 1 to 32 bits",
                "warning: variable `v`: quantization only matters for replicated variables",
                "error: variable `v`: only replicated variables have a notify function",
                "error: variable `v`: no function `Missing` to notify",
                "error: variable `w`: the notify function `Takes` must take no inputs",
            ]
        );
    }

    #[test]
    fn rpc_flags_are_checked() {
        let mut asset = GraphAsset::new(GraphKind::Component);
        asset.functions.push(Function {
            name: "A".into(),
            flags: vec![
                FunctionFlag::RpcServer,
                FunctionFlag::RpcClient,
                FunctionFlag::Pure,
            ],
            outputs: vec![Param::new("r", simple(PropertyType::I32))],
            ..Function::default()
        });
        asset.functions.push(Function {
            name: "B".into(),
            flags: vec![FunctionFlag::Reliable],
            ..Function::default()
        });
        assert_eq!(
            messages(&asset),
            [
                "error: function `A`: a function is one kind of RPC",
                "error: function `A`: an RPC can't be pure",
                "error: function `A`: an RPC has no outputs",
                "error: function `B`: only RPCs are reliable",
            ]
        );
        let mut library = GraphAsset::new(GraphKind::FunctionLibrary);
        library.functions.push(Function {
            name: "C".into(),
            flags: vec![FunctionFlag::RpcMulticast],
            ..Function::default()
        });
        assert_eq!(
            messages(&library),
            ["error: function `C`: only component functions can be RPCs"]
        );
    }

    #[test]
    fn node_ids_keys_and_links_are_checked() {
        let mut asset = GraphAsset::new(GraphKind::Component);
        let mut graph = EventGraph {
            name: "EventGraph".into(),
            nodes: vec![
                Node::new(NodeId(1), "event.Tick", [0.0, 0.0]),
                Node::new(NodeId(1), "not a key", [0.0, 0.0]),
            ],
            links: vec![Link::new(
                PinRef::new(NodeId(1), "then"),
                PinRef::new(NodeId(7), "exec"),
            )],
            comments: vec![Comment {
                id: NodeId(1),
                pos: [0.0, 0.0],
                size: [1.0, 1.0],
                text: String::new(),
                color: None,
            }],
        };
        graph.nodes[0]
            .pins
            .insert(String::new(), PropertyLiteral::Bool(true));
        asset.event_graphs.push(graph);
        assert_eq!(
            messages(&asset),
            [
                "error: event graph `EventGraph`, node 1: two nodes or comments have the id 1",
                "error: event graph `EventGraph`, node 1: two nodes or comments have the id 1",
                "error: event graph `EventGraph`, node 1: a pin has no name",
                "error: event graph `EventGraph`, node 1: `not a key` is not a node key",
                "error: event graph `EventGraph`, node 7, pin `exec`: a link refers to node 7, which doesn't exist",
            ]
        );
        let warnings = asset.unknown_keys(&|key| key == "event.Tick");
        assert_eq!(warnings.len(), 1);
        assert_eq!(
            warnings[0].to_string(),
            "warning: event graph `EventGraph`, node 1: unknown node `not a key`; it is kept but does nothing"
        );
    }
}
