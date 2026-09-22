//! Fuzz targets: the loader, compiler and VM against whatever they're given.
//!
//! [`run`] takes arbitrary bytes for a [`Target`] and pushes them as far as they go against a
//! [`Fixture`] (a registry describing a small engine and module): graph text is loaded,
//! written back and read again; assets are compiled; compiled graphs have every event fired
//! (with a host that refuses everything and one that obliges), every function called, ticks
//! run, and the debugger stepping through them. Nothing may panic, loop without end or
//! allocate without bound, whatever the bytes. [`seeds`] gives inputs to start from and
//! [`mutate`] derives new ones.
//!
//! Two drivers use this: `crates/ackee_graph/fuzz` (libFuzzer targets for `cargo fuzz`, with
//! seed corpora from the `graph_fuzz_seeds` example) and `tests/robustness.rs`, which runs both
//! targets as part of the test suite, or for as long as `ACKEE_FUZZ_SECONDS` says.
//! `scripts/fuzz.sh` runs whichever is available.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use ackee_reflect::{
    EnumDesc, EventDesc, FieldDesc, FunctionDesc, FunctionFlags, ParamDesc, TypeDesc,
};
use ackee_scene::format::PropertyLiteral;
use ackee_scene::reflected::EngineComponents;

use crate::asset::{
    EventGraph, Function, FunctionFlag, GraphAsset, GraphBody, GraphKind, Link, Local, Macro, Node,
    NodeId, Param, PinRef,
};
use crate::compile::{BodyKind, CompiledGraph};
use crate::diagnostic::Section;
use crate::registry::{ComponentDesc, GraphContext, NodeRegistry, PinDir, PinKind};
use crate::types::{PinType, TypeExpr};
use crate::vm::{self, StepMode, Value};

/// The largest input the targets take. Graph files this size already hold hundreds of nodes.
pub const MAX_INPUT: usize = 16 * 1024;

/// What the bytes are fed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// Graph text: loaded, written back and read again, compiled, and run if it compiles.
    Load,
    /// Choices for building a graph from the registry's catalog (random nodes, links, pin
    /// values and settings), which is then written, read back, compiled and run. Reaches the
    /// compiler and the VM far more often than text does.
    Build,
}

impl Target {
    pub const ALL: [Self; 2] = [Self::Load, Self::Build];

    /// The target's name: its libFuzzer binary in `crates/ackee_graph/fuzz` and its corpus
    /// directory.
    pub fn name(self) -> &'static str {
        match self {
            Self::Load => "graph_load",
            Self::Build => "graph_build",
        }
    }
}

/// How far an input got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Not UTF-8, or not a graph file.
    Unreadable,
    /// Loaded, but the compiler refused it.
    Refused,
    /// Compiled and ran.
    Ran,
}

/// Counts of outcomes over many inputs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub unreadable: u64,
    pub refused: u64,
    pub ran: u64,
}

impl Tally {
    pub fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Unreadable => self.unreadable += 1,
            Outcome::Refused => self.refused += 1,
            Outcome::Ran => self.ran += 1,
        }
    }

    pub fn merge(&mut self, other: Tally) {
        self.unreadable += other.unreadable;
        self.refused += other.refused;
        self.ran += other.ran;
    }

    pub fn total(&self) -> u64 {
        self.unreadable + self.refused + self.ran
    }
}

/// What the targets run against.
pub struct Fixture {
    registry: NodeRegistry,
}

impl std::fmt::Debug for Fixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fixture").finish_non_exhaustive()
    }
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

impl Fixture {
    pub fn new() -> Self {
        Self {
            registry: registry(),
        }
    }

    pub fn registry(&self) -> &NodeRegistry {
        &self.registry
    }
}

/// A graph-callable function description.
pub fn function(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
) -> FunctionDesc {
    FunctionDesc {
        name: name.into(),
        flags: flags | FunctionFlags::GRAPH_CALLABLE,
        params: params
            .iter()
            .map(|(n, ty)| ParamDesc {
                name: (*n).into(),
                ty: ty.clone(),
            })
            .collect(),
        returns,
    }
}

/// The `doors.DoorMode` enum of the fixture's module.
pub fn door_mode() -> Arc<EnumDesc> {
    Arc::new(EnumDesc {
        name: "DoorMode".into(),
        values: vec![("Swinging".into(), 0), ("Sliding".into(), 1)],
    })
}

/// A registry describing a small engine and module: the built-in nodes, three natives, the
/// engine's scene components, an enum and a native `keypad_rust.Keypad` component with a
/// function and an event. The crate's tests compile against it too.
pub fn registry() -> NodeRegistry {
    let mut registry = NodeRegistry::with_builtins();
    registry.add_natives(&[
        function(
            "log",
            FunctionFlags::default(),
            &[("message", TypeDesc::String)],
            None,
        ),
        function(
            "find_entity",
            FunctionFlags::PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Entity),
        ),
        function(
            "play_sound",
            FunctionFlags::default(),
            &[("path", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            None,
        ),
    ]);
    registry.add_engine_components(&EngineComponents::with_scene_components());
    registry.add_enum("doors.DoorMode", door_mode());
    registry.add_component(ComponentDesc {
        name: "keypad_rust.Keypad".into(),
        fields: vec![FieldDesc::new("code", TypeDesc::String, 0)],
        read_only: Vec::new(),
        functions: vec![function(
            "CheckCode",
            FunctionFlags::default(),
            &[("Code", TypeDesc::String)],
            Some(TypeDesc::Bool),
        )],
        events: vec![EventDesc {
            name: "CodeAccepted".into(),
            params: vec![ParamDesc {
                name: "Code".into(),
                ty: TypeDesc::String,
            }],
        }],
    });
    registry
}

// ----- Choices ---------------------------------------------------------------------------

/// Where random choices come from.
pub trait Source {
    fn next_u64(&mut self) -> u64;

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

fn pick<'a, T>(source: &mut impl Source, items: &'a [T]) -> &'a T {
    &items[source.below(items.len())]
}

/// xorshift64*: small, deterministic, good enough to pick things.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
}

impl Source for Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Choices read from fuzzer bytes, eight at a time; past the end, a generator seeded from the
/// bytes carries on, so short inputs still build whole graphs.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
    rest: Rng,
}

impl<'a> Bytes<'a> {
    fn new(data: &'a [u8]) -> Self {
        let seed = data.iter().fold(0x9E37_79B9_7F4A_7C15_u64, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3)
        });
        Self {
            data,
            at: 0,
            rest: Rng::new(seed),
        }
    }
}

impl Source for Bytes<'_> {
    fn next_u64(&mut self) -> u64 {
        match self.data.get(self.at..self.at + 8) {
            Some(chunk) => {
                self.at += 8;
                u64::from_le_bytes(chunk.try_into().expect("eight bytes"))
            }
            None => self.rest.next_u64(),
        }
    }
}

// ----- Running -----------------------------------------------------------------------------

/// Runs one input through a target. Panics (the fuzzers' crash) if the loader, compiler or VM
/// misbehave.
pub fn run(target: Target, fixture: &Fixture, data: &[u8]) -> Outcome {
    let data = &data[..data.len().min(MAX_INPUT)];
    match target {
        Target::Load => {
            let Ok(text) = std::str::from_utf8(data) else {
                return Outcome::Unreadable;
            };
            match GraphAsset::parse(text, Path::new("fuzz.graph.ron")) {
                Ok(asset) => check(fixture, &asset),
                Err(_) => Outcome::Unreadable,
            }
        }
        Target::Build => check(fixture, &build(fixture, &mut Bytes::new(data))),
    }
}

/// Writes, rereads, compiles and runs an asset.
fn check(fixture: &Fixture, asset: &GraphAsset) -> Outcome {
    let text = asset.to_ron();
    let reread = GraphAsset::parse(&text, Path::new("written.graph.ron"))
        .unwrap_or_else(|e| panic!("a written asset doesn't read back: {e}\n{text}"));
    assert_eq!(
        reread.to_ron(),
        text,
        "writing a reread asset changes it:\n{text}"
    );
    let _ = asset.validate();
    let output = asset.compile(&fixture.registry);
    let Some(graph) = output.graph else {
        return Outcome::Refused;
    };
    for body in &graph.bodies {
        assert_eq!(body.code.len(), body.origins.len());
        let _ = graph.disassemble(body);
    }
    run_everything(&graph);
    Outcome::Ran
}

/// A host that answers every request with a plausible value.
struct Obliging;

impl vm::Host for Obliging {
    fn call_native(&mut self, _: u32, _: &str, _: &[&Value]) -> Result<Option<Value>, String> {
        Ok(Some(Value::Entity(0)))
    }
    fn call_component(
        &mut self,
        _: u64,
        _: &str,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Ok(vec![Value::Bool(true)])
    }
    fn call_library(&mut self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("no libraries".into())
    }
    fn get_field(&mut self, _: u64, _: &str, _: &str) -> Result<Value, String> {
        Ok(Value::Vec3([0.0; 3]))
    }
    fn set_field(&mut self, _: u64, _: &str, _: &str, _: &Value) -> Result<(), String> {
        Ok(())
    }
    fn has_authority(&mut self, _: u64) -> bool {
        false
    }
}

/// Fires every event with default arguments, calls every function, ticks, then does it again
/// with the debugger stopping at every node and stepping through. Runtime errors are fine;
/// panics are not.
fn run_everything(graph: &CompiledGraph) {
    let program = vm::Program::new(graph.clone());
    let mut instance = program.instantiate();
    let graph = program.graph().clone();
    let defaults = |body: u16, regs: &[crate::compile::Reg]| -> Vec<Value> {
        let body = &graph.bodies[body as usize];
        regs.iter()
            .map(|r| {
                body.registers
                    .get(r.0 as usize)
                    .map_or(Value::Bool(false), Value::default_for_slot)
            })
            .collect()
    };
    for round in 0..3 {
        if round == 2 {
            let debugger = instance.debugger_mut();
            for body in &graph.bodies {
                for (_, origin) in &body.stops {
                    debugger.set_breakpoint(body.section.clone(), origin.node, true);
                }
            }
        }
        let mut host: Box<dyn vm::Host> = if round == 0 {
            Box::new(vm::NoHost)
        } else {
            Box::new(Obliging)
        };
        for (index, event) in graph.events.iter().enumerate() {
            let args = defaults(event.body, &event.params);
            let _ = vm::fire(&program, &mut instance, host.as_mut(), index, &args);
            step_through(&program, &mut instance, host.as_mut());
        }
        let _ = vm::notify_replicated(&program, &mut instance, host.as_mut(), "v0");
        step_through(&program, &mut instance, host.as_mut());
        for (name, body) in &graph.functions {
            let BodyKind::Function { params, .. } = &graph.bodies[*body as usize].kind else {
                continue;
            };
            let args = defaults(*body, params);
            let _ = vm::call(&program, &mut instance, host.as_mut(), name, &args);
            step_through(&program, &mut instance, host.as_mut());
        }
        for _ in 0..3 {
            let _ = vm::tick(&program, &mut instance, host.as_mut(), 0.4);
            step_through(&program, &mut instance, host.as_mut());
        }
    }
    instance.stop_debugging();
}

/// While the instance is paused: reads its stack and pin values, then steps, cycling through
/// the step modes, for a bounded number of steps before continuing to the end.
fn step_through(program: &vm::Program, instance: &mut vm::Instance, host: &mut dyn vm::Host) {
    const MODES: [StepMode; 3] = [StepMode::Over, StepMode::Into, StepMode::Out];
    for step in 0..64 {
        if !instance.debugger().is_some_and(|d| d.is_paused()) {
            return;
        }
        if let Some(stack) = vm::paused_stack(program, instance) {
            for entry in stack {
                for pin in ["Value", "Result", "then", "Nope"] {
                    let _ = vm::pin_value(program, instance, &entry.section, entry.node, pin);
                }
            }
        }
        let mode = if step == 63 {
            StepMode::Continue
        } else {
            MODES[step % MODES.len()]
        };
        if !matches!(
            vm::resume(program, instance, host, mode),
            Ok(vm::Resumed::Paused)
        ) {
            return;
        }
    }
    // Still paused after continuing: breakpoints on every node stop it again. Turn them off
    // and let it finish.
    instance.debugger_mut().clear_breakpoints();
    let _ = vm::resume(program, instance, host, StepMode::Continue);
}

// ----- Building graphs from choices --------------------------------------------------------

fn literal(source: &mut impl Source, depth: usize) -> PropertyLiteral {
    match source.below(if depth > 1 { 4 } else { 6 }) {
        0 => PropertyLiteral::Bool(source.chance(50)),
        1 => PropertyLiteral::Number(*pick(
            source,
            &[
                0.0,
                1.0,
                -1.0,
                2.5,
                16.0,
                17.0,
                1e30,
                -7.0,
                f64::from(u32::MAX),
                f64::NAN,
            ],
        )),
        2 => PropertyLiteral::Text(
            pick(source, &["", "Sliding", "hi", "Jump", "x y", "v0", "F"]).to_string(),
        ),
        3 => PropertyLiteral::Vector((0..source.below(5)).map(|i| i as f64).collect()),
        4 => PropertyLiteral::List(
            (0..source.below(4))
                .map(|_| literal(source, depth + 1))
                .collect(),
        ),
        _ => PropertyLiteral::Map(
            (0..source.below(3))
                .map(|_| {
                    (
                        pick(source, &["name", "type", "x"]).to_string(),
                        literal(source, depth + 1),
                    )
                })
                .collect(),
        ),
    }
}

/// Fills a body with catalog nodes and links between their pins. Sensible bodies only link
/// outputs to inputs of the same sort and type, once per input, and keep nodes where they
/// may be, so some of them compile.
fn populate(
    fixture: &Fixture,
    source: &mut impl Source,
    asset: &GraphAsset,
    section: &Section,
    sensible: bool,
) -> (Vec<Node>, Vec<Link>) {
    let registry = &fixture.registry;
    let ctx = GraphContext::new(asset, section);
    let catalog: Vec<_> = registry
        .catalog(&ctx)
        .into_iter()
        .filter(|e| {
            !sensible
                || match section {
                    Section::EventGraph(_) => true,
                    _ => !["event.", "on.", "latent."]
                        .iter()
                        .any(|p| e.key.starts_with(p)),
                }
        })
        .collect();
    let mut nodes: Vec<Node> = Vec::new();
    let mut defs = Vec::new();
    let mut events = BTreeSet::new();
    for i in 0..source.below(12) + 1 {
        let entry = pick(source, &catalog);
        if sensible && entry.key.starts_with("event.") && !events.insert(entry.key.clone()) {
            continue;
        }
        let id = if !sensible && source.chance(3) {
            NodeId(u32::MAX - source.below(2) as u32)
        } else {
            NodeId(i as u32 + 1 + source.below(2) as u32 * 100)
        };
        let mut node = Node::new(id, entry.key.clone(), [0.0, 0.0]);
        node.settings = entry.settings.clone();
        if !sensible && source.chance(10) {
            node.settings.insert(
                pick(
                    source,
                    &["outputs", "cases", "name", "params", "max_iterations"],
                )
                .to_string(),
                literal(source, 0),
            );
        }
        if !sensible && source.chance(5) {
            node.key = pick(
                source,
                &[
                    "future.Thing",
                    "self.get.nope",
                    "flow.SwitchEnum.Nope",
                    "self.macro.M",
                ],
            )
            .to_string();
        }
        if let Ok(def) = registry.resolve(&node, &ctx) {
            if !sensible {
                for pin in &def.pins {
                    if source.chance(15) {
                        node.pins.insert(pin.name.clone(), literal(source, 0));
                    }
                }
            }
            defs.push((id, def));
        }
        nodes.push(node);
    }
    let mut links = Vec::new();
    if sensible {
        let mut taken = BTreeSet::new();
        for _ in 0..nodes.len() * 3 {
            if defs.len() < 2 {
                break;
            }
            let (a, da) = pick(source, &defs);
            let (b, db) = pick(source, &defs);
            let outs: Vec<_> = da.pins.iter().filter(|p| p.dir == PinDir::Out).collect();
            let ins: Vec<_> = db.pins.iter().filter(|p| p.dir == PinDir::In).collect();
            if outs.is_empty() || ins.is_empty() {
                continue;
            }
            let out = *pick(source, &outs);
            let inp = *pick(source, &ins);
            let compatible = match (&out.kind, &inp.kind) {
                (PinKind::Exec, PinKind::Exec) => true,
                // A pose joins a pose and nothing else, not even a wildcard.
                (PinKind::Pose, PinKind::Pose) => true,
                (PinKind::Value(x), PinKind::Value(y)) => x == y,
                (PinKind::Wildcard(_), PinKind::Value(_) | PinKind::Wildcard(_))
                | (PinKind::Value(_), PinKind::Wildcard(_)) => true,
                _ => false,
            };
            let key = if out.kind.is_exec() {
                (*a, out.name.clone(), true)
            } else {
                (*b, inp.name.clone(), false)
            };
            if compatible && taken.insert(key) {
                links.push(Link::new(
                    PinRef::new(*a, out.name.clone()),
                    PinRef::new(*b, inp.name.clone()),
                ));
            }
        }
    } else {
        let mut pins: Vec<(NodeId, String)> = defs
            .iter()
            .flat_map(|(id, def)| def.pins.iter().map(move |p| (*id, p.name.clone())))
            .collect();
        pins.extend(nodes.iter().map(|n| (n.id, "Nope".to_owned())));
        for _ in 0..source.below(nodes.len() * 3 + 1) {
            let (a, pa) = pick(source, &pins).clone();
            let (b, pb) = pick(source, &pins).clone();
            links.push(Link::new(PinRef::new(a, pa), PinRef::new(b, pb)));
        }
    }
    (nodes, links)
}

/// A graph asset built from choices: variables of every sort, a function with a parameter,
/// an output and a local, a macro with wildcards, and an event graph, each filled from the
/// catalog. Half of them are sensible enough to compile now and then.
pub fn build(fixture: &Fixture, source: &mut impl Source) -> GraphAsset {
    if source.chance(25) {
        return build_animation(fixture, source);
    }
    let sensible = source.chance(50);
    let mut asset = GraphAsset::new(if sensible {
        GraphKind::Component
    } else {
        *pick(
            source,
            &[
                GraphKind::Component,
                GraphKind::FunctionLibrary,
                GraphKind::MacroLibrary,
            ],
        )
    });
    let all_types = [
        "i32",
        "f32",
        "bool",
        "string",
        "array<asset>",
        "DoorMode",
        "vec3",
        "quat",
        "Nope",
    ];
    let types = if sensible {
        &all_types[..8]
    } else {
        &all_types[..]
    };
    for (i, ty) in types.iter().enumerate() {
        if source.chance(60) {
            let ty = TypeExpr::parse(ty).expect("the listed types parse");
            let mut variable = crate::asset::Variable::new(format!("v{i}"), ty);
            if !sensible && source.chance(30) {
                variable.default = Some(literal(source, 0));
            }
            asset.variables.push(variable);
        }
    }
    let mut ty = || TypeExpr::parse(pick(source, types)).expect("the listed types parse");
    let (input, output, local) = (ty(), ty(), ty());
    asset.functions.push(Function {
        name: "F".into(),
        inputs: vec![Param::new("a", input)],
        outputs: vec![Param::new("b", output)],
        locals: vec![Local {
            name: "l".into(),
            ty: local,
            default: (!sensible && source.chance(30)).then(|| literal(source, 0)),
        }],
        flags: if !sensible && source.chance(30) {
            vec![FunctionFlag::Pure]
        } else {
            Vec::new()
        },
        ..Function::default()
    });
    asset.macros.push(Macro {
        name: "M".into(),
        inputs: vec![
            Param::new("In", PinType::Exec),
            Param::new("W", PinType::Wildcard),
        ],
        outputs: vec![
            Param::new("Out", PinType::Exec),
            Param::new("R", PinType::Wildcard),
        ],
        ..Macro::default()
    });
    asset.event_graphs.push(EventGraph {
        name: "EventGraph".into(),
        ..EventGraph::default()
    });
    for (index, section) in [
        Section::EventGraph("EventGraph".into()),
        Section::Function("F".into()),
        Section::Macro("M".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let (nodes, links) = populate(fixture, source, &asset, &section, sensible);
        let body: &mut dyn GraphBody = match index {
            0 => &mut asset.event_graphs[0],
            1 => &mut asset.functions[0],
            _ => &mut asset.macros[0],
        };
        *body.nodes_mut() = nodes;
        *body.links_mut() = links;
    }
    asset
}

/// An animation graph built from choices: parameters of the kinds the engine sets, a state
/// machine over pose functions and condition functions, and an event graph filled from the
/// animation catalog. Poses appear only where they are legal — a function's outputs and the
/// pose nodes' pins — because that is the only way to reach the compiler's pose paths at all.
fn build_animation(fixture: &Fixture, source: &mut impl Source) -> GraphAsset {
    let sensible = source.chance(60);
    let mut asset = GraphAsset::new(GraphKind::Animation);
    for (index, ty) in ["f32", "bool", "i32", "vec2", "string", "DoorMode"]
        .iter()
        .enumerate()
    {
        if source.chance(70) {
            let ty = TypeExpr::parse(ty).expect("the listed types parse");
            asset
                .variables
                .push(crate::asset::Variable::new(format!("v{index}"), ty));
        }
    }
    let states = source.below(3) + 1;
    let transitions = source.below(3);
    for index in 0..states {
        asset.functions.push(Function {
            name: format!("P{index}"),
            outputs: vec![Param::new("Pose", PinType::Pose)],
            flags: vec![FunctionFlag::Pure],
            ..Function::default()
        });
    }
    for index in 0..transitions {
        asset.functions.push(Function {
            name: format!("C{index}"),
            outputs: vec![Param::new(
                "Result",
                TypeExpr::parse("bool").expect("bool parses"),
            )],
            flags: vec![FunctionFlag::Pure],
            ..Function::default()
        });
    }
    asset.state_machines.push(crate::asset::StateMachine {
        name: "Machine".into(),
        entry: if sensible { "S0".into() } else { "Sx".into() },
        states: (0..states)
            .map(|i| crate::asset::State::new(format!("S{i}"), format!("P{i}")))
            .collect(),
        transitions: (0..transitions)
            .map(|i| {
                crate::asset::Transition::new(
                    format!("S{}", i % states),
                    format!("S{}", (i + 1) % states),
                    &format!("C{i}"),
                    if sensible { 0.2 } else { -1.0 },
                )
            })
            .collect(),
    });
    asset.event_graphs.push(EventGraph {
        name: "EventGraph".into(),
        ..EventGraph::default()
    });
    let sections: Vec<Section> = std::iter::once(Section::EventGraph("EventGraph".into()))
        .chain(
            asset
                .functions
                .iter()
                .map(|f| Section::Function(f.name.clone())),
        )
        .collect();
    for (index, section) in sections.into_iter().enumerate() {
        let (nodes, links) = populate(fixture, source, &asset, &section, sensible);
        let body: &mut dyn GraphBody = match index {
            0 => &mut asset.event_graphs[0],
            other => &mut asset.functions[other - 1],
        };
        *body.nodes_mut() = nodes;
        *body.links_mut() = links;
    }
    asset
}

// ----- Seeds and mutations -----------------------------------------------------------------

/// A door component written by hand (the crate's test data).
const DOOR: &str = include_str!("../tests/data/door.graph.ron");

/// An animation graph written by hand: a state machine over a clip and a blend space.
const LOCOMOTION: &str = include_str!("../tests/data/locomotion.animgraph.ron");

/// Macros instancing macros: each level holds several instances of the next.
const NESTED_MACROS: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "count", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.Tick"),
                (id: 2, key: "self.macro.A"),
            ],
            links: [
                (from: (1, "then"), to: (2, "In")),
            ],
        ),
    ],
    macros: [
        (
            name: "A",
            inputs: [(name: "In", type: "exec")],
            outputs: [(name: "Out", type: "exec")],
            nodes: [
                (id: 1, key: "macro.Entry"),
                (id: 2, key: "self.macro.B"),
                (id: 3, key: "self.macro.B"),
                (id: 4, key: "macro.Exit"),
            ],
            links: [
                (from: (1, "In"), to: (2, "In")),
                (from: (2, "Out"), to: (3, "In")),
                (from: (3, "Out"), to: (4, "Out")),
            ],
        ),
        (
            name: "B",
            inputs: [(name: "In", type: "exec")],
            outputs: [(name: "Out", type: "exec")],
            nodes: [
                (id: 1, key: "macro.Entry"),
                (id: 2, key: "self.set.count", pins: {"Value": 1.0}),
                (id: 3, key: "macro.Exit"),
            ],
            links: [
                (from: (1, "In"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "Out")),
            ],
        ),
    ],
)"#;

/// Valid inputs to start from: for graph text, the hand-written door, nested macros and
/// generated graphs that compile; for building, byte strings that build graphs that compile.
pub fn seeds(fixture: &Fixture, target: Target) -> Vec<Vec<u8>> {
    let mut rng = Rng::new(0x5EED_6EA9);
    let mut out = Vec::new();
    if target == Target::Load {
        out.push(DOOR.as_bytes().to_vec());
        out.push(LOCOMOTION.as_bytes().to_vec());
        out.push(NESTED_MACROS.as_bytes().to_vec());
    }
    let mut tries = 0;
    while out.len() < 16 && tries < 2000 {
        tries += 1;
        let bytes: Vec<u8> = (0..256).map(|_| rng.next_u64() as u8).collect();
        let asset = build(fixture, &mut Bytes::new(&bytes));
        if asset.compile(&fixture.registry).graph.is_none() {
            continue;
        }
        out.push(match target {
            Target::Load => asset.to_ron().into_bytes(),
            Target::Build => bytes,
        });
    }
    out
}

/// Pieces of graph text worth splicing in.
const TOKENS: &[&str] = &[
    "4294967295",
    "4294967296",
    "-1",
    "0",
    "16",
    "17",
    "100000",
    "1e39",
    "NaN",
    "inf",
    "\"\"",
    "\"self.macro.A\"",
    "\"self.macro.M\"",
    "\"flow.Sequence\"",
    "\"flow.While\"",
    "\"flow.SwitchInt\"",
    "\"latent.Delay\"",
    "\"event.Custom\"",
    "\"array<array<i32>>\"",
    "\"pose\"",
    "\"anim.StateMachine\"",
    "\"anim.Output\"",
    "Animation,",
    "\"Stats[1000000000]\"",
    "(id: 4294967295, key: \"flow.Reroute\"),",
    "(from: (1, \"then\"), to: (1, \"exec\")),",
    "Some(",
    "None",
    "[]",
    "{}",
    "()",
    ",",
    "\n",
];

/// A new input from `input`, possibly with a piece of `other`: bytes replaced, inserted or
/// removed, spans removed, repeated or copied from the other input, and graph tokens
/// (extreme numbers, keys, a self link) spliced in. At most [`MAX_INPUT`] bytes.
pub fn mutate(source: &mut impl Source, input: &[u8], other: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8] = b"(){}[]:,\"\\ 0123456789.-eE_abcxyzSomeNnuvtr\n";
    let mut out = input.to_vec();
    for _ in 0..source.below(4) + 1 {
        let at = source.below(out.len() + 1);
        match source.below(8) {
            0 if at < out.len() => out[at] = *pick(source, ALPHABET),
            1 if at < out.len() => {
                out.remove(at);
            }
            2 => out.insert(at, *pick(source, ALPHABET)),
            3 if at < out.len() => {
                let end = (at + source.below(64) + 1).min(out.len());
                out.drain(at..end);
            }
            4 if at < out.len() => {
                let end = (at + source.below(128) + 1).min(out.len());
                let span = out[at..end].to_vec();
                let to = source.below(out.len() + 1);
                out.splice(to..to, span);
            }
            5 if !other.is_empty() => {
                let from = source.below(other.len());
                let end = (from + source.below(256) + 1).min(other.len());
                out.splice(at..at, other[from..end].iter().copied());
            }
            6 => {
                let token = pick(source, TOKENS).as_bytes();
                out.splice(at..at, token.iter().copied());
            }
            _ => {
                // Replace a run of digits with a token.
                if let Some(start) = (at..out.len()).find(|&i| out[i].is_ascii_digit()) {
                    let end = (start..out.len())
                        .find(|&i| !out[i].is_ascii_digit())
                        .unwrap_or(out.len());
                    let token = pick(source, &TOKENS[..10]).as_bytes();
                    out.splice(start..end, token.iter().copied());
                }
            }
        }
    }
    out.truncate(MAX_INPUT);
    out
}

/// An input that made a target panic.
#[derive(Debug, Clone)]
pub struct Crash {
    pub target: Target,
    pub input: Vec<u8>,
    pub message: String,
}

/// Runs `iterations` mutated inputs through a target, starting from its seeds and keeping
/// inputs that ran as further starting points. Stops at the first panic.
pub fn fuzz(fixture: &Fixture, target: Target, iterations: u64, seed: u64) -> Result<Tally, Crash> {
    let mut rng = Rng::new(seed);
    let mut corpus = seeds(fixture, target);
    let mut tally = Tally::default();
    for _ in 0..iterations {
        let input = {
            let a = pick(&mut rng, &corpus);
            let b = pick(&mut rng, &corpus);
            if target == Target::Build && rng.chance(20) {
                (0..rng.below(512) + 1)
                    .map(|_| rng.next_u64() as u8)
                    .collect()
            } else {
                mutate(&mut rng, a, b)
            }
        };
        let outcome =
            catch_unwind(AssertUnwindSafe(|| run(target, fixture, &input))).map_err(|payload| {
                Crash {
                    target,
                    message: payload
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                        .unwrap_or_default(),
                    input: input.clone(),
                }
            })?;
        tally.add(outcome);
        if outcome == Outcome::Ran && corpus.len() < 512 && rng.chance(10) {
            corpus.push(input);
        }
    }
    Ok(tally)
}
