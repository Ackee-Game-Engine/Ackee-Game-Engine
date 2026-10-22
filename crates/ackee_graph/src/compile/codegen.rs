//! Lowering the typed representation to register bytecode.
//!
//! Every value output pin gets a register. An impure node's code starts by evaluating the
//! pure nodes its inputs depend on, each once for that run of the node, then does its work,
//! then continues along its execution output (a jump, or [`Instr::Ret`] when the wire ends).
//! Code for a node's execution input is emitted once and jumped to from everywhere else.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ackee_reflect::{PropertyType, PropertyValue, TypeDesc};

use super::bytecode::{
    AnimNode, ConstId, Instr, Label, LocalCall, NameId, Operand, Origin, PinSlot, Reg, SlotType,
};
use super::typing::{Input, TypedBody, TypedNode};
use crate::asset::{NodeId, StateMachine};
use crate::diagnostic::{Diagnostic, Location, Section};
use crate::registry::{
    AnimOp, EventOp, FlowOp, LatentOp, MathFn, NetQuery, NodeKind, NodeOp, PinDir, PinKind,
    StructOp, TimerOp,
};

/// The constants, names and indices shared by all bodies of a graph.
#[derive(Debug, Default)]
pub(super) struct Pools {
    pub constants: Vec<PropertyValue>,
    pub names: Vec<String>,
    /// Variable name to slot.
    pub variables: BTreeMap<String, u16>,
    /// Function name to index in the compiled graph's function list.
    pub functions: BTreeMap<String, u16>,
    /// Custom event name to event index.
    pub custom_events: BTreeMap<String, u16>,
    /// Animation graphs: the asset's state machines, which the `State Machine` node's code
    /// walks to call every state's pose and every transition's condition.
    pub state_machines: Vec<StateMachine>,
    /// Animation graphs: the pose nodes, by the id they give the host.
    pub anim_nodes: Vec<AnimNode>,
}

/// FNV-1a over the text naming where a pose node sits.
fn hash32(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in text.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// What a pose node's id is hashed from: the graph it sits in, the id the author sees, and,
/// for a node a macro brought in, its id inside that macro. Nothing else, so an edit
/// somewhere else in the asset leaves the host's state for this node alone.
fn anim_key(section: &Section, origin: Origin) -> String {
    let place = match section {
        Section::Asset => "asset".to_owned(),
        Section::Variable(name) => format!("variable:{name}"),
        Section::EventGraph(name) => format!("event_graph:{name}"),
        Section::Function(name) => format!("function:{name}"),
        Section::Macro(name) => format!("macro:{name}"),
        Section::StateMachine(name) => format!("state_machine:{name}"),
    };
    match origin.inner {
        Some(inner) => format!("{place}#{}.{inner}", origin.node),
        None => format!("{place}#{}", origin.node),
    }
}

impl Pools {
    pub fn constant(&mut self, value: PropertyValue) -> ConstId {
        let index = match self.constants.iter().position(|c| *c == value) {
            Some(index) => index,
            None => {
                self.constants.push(value);
                self.constants.len() - 1
            }
        };
        ConstId(index as u32)
    }

    pub fn name(&mut self, name: &str) -> NameId {
        let index = match self.names.iter().position(|n| n == name) {
            Some(index) => index,
            None => {
                self.names.push(name.to_owned());
                self.names.len() - 1
            }
        };
        NameId(index as u32)
    }

    /// The id a pose node passes to the host. Hashed from where the node sits, so it holds
    /// across ticks and across recompiles; two nodes that hash alike are pushed apart here,
    /// and the table says which id ended up on which node.
    pub fn anim_id(&mut self, section: &Section, origin: Origin, native: &str) -> u32 {
        if let Some(node) = self
            .anim_nodes
            .iter()
            .find(|n| n.section == *section && n.origin == origin)
        {
            return node.id;
        }
        let mut id = hash32(&anim_key(section, origin)).max(1);
        while self.anim_nodes.iter().any(|n| n.id == id) {
            id = id.wrapping_add(1).max(1);
        }
        self.anim_nodes.push(AnimNode {
            id,
            section: section.clone(),
            origin,
            native: native.to_owned(),
        });
        id
    }
}

/// An execution input: a node and the index of one of its execution input pins.
type BlockKey = (NodeId, usize);

/// What a node's code ends with.
enum Tail {
    /// Continue with this block.
    Next(BlockKey),
    /// The chain ends.
    Ret,
    /// The node's code already ended every path.
    Done,
}

pub(super) struct Codegen<'a> {
    pools: &'a mut Pools,
    body: &'a TypedBody,
    pub code: Vec<Instr>,
    pub origins: Vec<Origin>,
    pub registers: Vec<SlotType>,
    /// A register holding the rest pose, made once per body and never written.
    rest_pose: Option<Reg>,
    outputs: BTreeMap<(NodeId, usize), Reg>,
    states: BTreeMap<(NodeId, &'static str), Reg>,
    pub locals: BTreeMap<String, Reg>,
    blocks: BTreeMap<BlockKey, Label>,
    pending: Vec<BlockKey>,
    patches: Vec<(usize, BlockKey)>,
    /// Pure nodes evaluated for the node being compiled.
    evaluated: BTreeSet<NodeId>,
    /// Nodes with code.
    compiled: BTreeSet<NodeId>,
    /// Impure nodes whose outputs were read, with a reader.
    read: BTreeMap<NodeId, (NodeId, String)>,
    /// Output pins something reads.
    used: BTreeSet<(NodeId, usize)>,
    origin: Origin,
    /// Registers that start at a value: pure nodes whose inputs are all constants, computed
    /// when compiled (Phase 38e).
    pub initial: BTreeMap<Reg, ConstId>,
    /// Pure nodes' outputs that hold strings, arrays and other shared values, cleared when an
    /// event ends (Phase 38e).
    pub scratch: BTreeSet<Reg>,
}

const PLACEHOLDER: Label = Label(u32::MAX);

impl<'a> Codegen<'a> {
    pub fn new(pools: &'a mut Pools, body: &'a TypedBody) -> Self {
        Self {
            pools,
            body,
            code: Vec::new(),
            origins: Vec::new(),
            registers: Vec::new(),
            rest_pose: None,
            outputs: BTreeMap::new(),
            states: BTreeMap::new(),
            locals: BTreeMap::new(),
            blocks: BTreeMap::new(),
            pending: Vec::new(),
            patches: Vec::new(),
            evaluated: BTreeSet::new(),
            compiled: BTreeSet::new(),
            read: BTreeMap::new(),
            used: body
                .nodes
                .values()
                .flat_map(|n| &n.inputs)
                .filter_map(|i| match i {
                    Input::Link { node, pin, .. } => Some((*node, *pin)),
                    _ => None,
                })
                .collect(),
            origin: Origin {
                node: NodeId(0),
                inner: None,
            },
            initial: BTreeMap::new(),
            scratch: BTreeSet::new(),
        }
    }

    /// A math node's result when every input is a constant, computed now with the VM's own
    /// operations, as a constant; `None` when it can't be computed or isn't a value a constant
    /// holds exactly.
    fn fold(&mut self, func: MathFn, kind: PropertyType, args: &[Operand]) -> Option<ConstId> {
        let values: Vec<crate::vm::Value> = args
            .iter()
            .map(|a| match a {
                Operand::Const(c) => {
                    Some(crate::vm::Value::from(&self.pools.constants[c.0 as usize]))
                }
                Operand::Reg(_) => None,
            })
            .collect::<Option<_>>()?;
        let value = crate::vm::fold_math(func, kind, &values)?;
        let constant = PropertyValue::from(&value);
        (crate::vm::Value::from(&constant) == value).then_some(())?;
        Some(self.pools.constant(constant))
    }

    /// Notes a pure node's output register for clearing when the event ends, when its type
    /// holds a shared value.
    fn note_scratch(&mut self, regs: &[Reg]) {
        for reg in regs {
            let shared = matches!(
                self.registers[reg.0 as usize].value(),
                Some(TypeDesc::String | TypeDesc::Asset | TypeDesc::Array(_) | TypeDesc::Struct(_))
            );
            if shared && !self.initial.contains_key(reg) {
                self.scratch.insert(*reg);
            }
        }
    }

    fn node(&self, id: NodeId) -> &'a TypedNode {
        &self.body.nodes[&id]
    }

    fn emit(&mut self, instr: Instr) -> usize {
        self.code.push(instr);
        self.origins.push(self.origin);
        self.code.len() - 1
    }

    fn here(&self) -> Label {
        Label(self.code.len() as u32)
    }

    /// Points a jump emitted at `at` to the current position.
    fn land(&mut self, at: usize) {
        let here = self.here();
        match &mut self.code[at] {
            Instr::Jump { target }
            | Instr::JumpIf { target, .. }
            | Instr::JumpIfNot { target, .. }
            | Instr::CallLocal { target } => *target = here,
            _ => unreachable!("only jumps land"),
        }
    }

    pub fn register(&mut self, ty: TypeDesc) -> Reg {
        self.slot(SlotType::Value(ty))
    }

    fn slot(&mut self, slot: SlotType) -> Reg {
        self.registers.push(slot);
        Reg((self.registers.len() - 1) as u16)
    }

    /// A register of a slot type worked out elsewhere (a function's parameters).
    pub fn register_slot(&mut self, slot: SlotType) -> Reg {
        self.slot(slot)
    }

    /// A register holding the rest pose. Pose handles never come from constants, which are
    /// reflected values, so the rest pose is a register that starts at handle 0 and that no
    /// instruction ever writes.
    fn rest_pose(&mut self) -> Reg {
        match self.rest_pose {
            Some(reg) => reg,
            None => {
                let reg = self.slot(SlotType::Pose);
                self.rest_pose = Some(reg);
                reg
            }
        }
    }

    /// The register of a value output pin.
    pub fn output(&mut self, node: NodeId, pin: usize) -> Reg {
        if let Some(reg) = self.outputs.get(&(node, pin)) {
            return *reg;
        }
        let reg = if self.node(node).def.pins[pin].kind.is_pose() {
            self.slot(SlotType::Pose)
        } else {
            let ty = self.node(node).types[pin].clone().unwrap_or(TypeDesc::Bool);
            self.register(ty)
        };
        self.outputs.insert((node, pin), reg);
        reg
    }

    /// Copies `src` into a Set node's `Value` output, if anything reads it.
    fn pass_through(&mut self, node: NodeId, src: Operand) {
        let index = self.node(node).pin_index("Value", PinDir::Out);
        if self.used.contains(&(node, index)) {
            let dst = self.output(node, index);
            self.emit(Instr::Copy { dst, src });
        }
    }

    fn output_named(&mut self, node: NodeId, pin: &str) -> Reg {
        let index = self.node(node).pin_index(pin, PinDir::Out);
        self.output(node, index)
    }

    /// A register holding node state that persists between runs of the node.
    fn state(&mut self, node: NodeId, name: &'static str, ty: TypeDesc) -> Reg {
        if let Some(reg) = self.states.get(&(node, name)) {
            return *reg;
        }
        let reg = self.register(ty);
        self.states.insert((node, name), reg);
        reg
    }

    fn constant(&mut self, value: PropertyValue) -> Operand {
        Operand::Const(self.pools.constant(value))
    }

    /// The value of an input pin, evaluating the pure nodes it depends on.
    fn input(&mut self, node: NodeId, pin: usize) -> Operand {
        let typed = self.node(node);
        if typed.def.pins[pin].kind.is_pose() && !matches!(typed.inputs[pin], Input::Link { .. }) {
            // Nothing is wired to this pose input, so it plays the rest pose.
            return Operand::Reg(self.rest_pose());
        }
        match typed.inputs[pin].clone() {
            Input::Const(value) => self.constant(value),
            Input::None => {
                let ty = typed.types[pin].clone().unwrap_or(TypeDesc::Bool);
                self.constant(PropertyValue::default_for(&ty))
            }
            Input::Link {
                node: source,
                pin: source_pin,
                field,
                convert,
            } => {
                let source_node = self.node(source);
                if source_node.def.kind == NodeKind::Pure {
                    self.evaluate(source);
                } else if !matches!(source_node.def.kind, NodeKind::Entry) {
                    self.read
                        .entry(source)
                        .or_insert((node, typed.def.pins[pin].name.clone()));
                }
                let mut reg = self.output(source, source_pin);
                if let Some(field) = field {
                    reg = self.split_field(source, source_pin, reg, field);
                }
                match convert {
                    None => Operand::Reg(reg),
                    Some((from, to)) => {
                        let ty = typed.types[pin].clone().unwrap_or(TypeDesc::Bool);
                        let dst = self.register(ty);
                        self.emit(Instr::Convert {
                            from,
                            to,
                            dst,
                            src: Operand::Reg(reg),
                        });
                        Operand::Reg(dst)
                    }
                }
            }
        }
    }

    /// One field of a struct output that a link splits: read into a register of its own for
    /// each input it feeds.
    fn split_field(&mut self, source: NodeId, pin: usize, src: Reg, field: String) -> Reg {
        let ty = match &self.node(source).types[pin] {
            Some(TypeDesc::Struct(desc)) => desc
                .fields
                .iter()
                .find(|f| f.name == field)
                .map(|f| f.ty.clone()),
            _ => None,
        }
        .unwrap_or(TypeDesc::Bool);
        let dst = self.register(ty);
        self.emit(Instr::Struct {
            op: StructOp::Break,
            fields: Arc::from([field]),
            args: Box::new([Operand::Reg(src)]),
            outs: Box::new([dst]),
        });
        dst
    }

    fn input_named(&mut self, node: NodeId, pin: &str) -> Operand {
        let index = self.node(node).pin_index(pin, PinDir::In);
        self.input(node, index)
    }

    /// Every value input, in pin order.
    fn value_inputs(&mut self, node: NodeId) -> Vec<Operand> {
        let pins: Vec<usize> = self
            .node(node)
            .def
            .pins
            .iter()
            .enumerate()
            .filter(|(_, p)| p.dir == PinDir::In && !p.kind.is_exec())
            .map(|(i, _)| i)
            .collect();
        pins.into_iter().map(|i| self.input(node, i)).collect()
    }

    /// Every value output's register, in pin order.
    fn value_outputs(&mut self, node: NodeId) -> Vec<Reg> {
        let pins: Vec<usize> = self
            .node(node)
            .def
            .pins
            .iter()
            .enumerate()
            .filter(|(_, p)| p.dir == PinDir::Out && !p.kind.is_exec())
            .map(|(i, _)| i)
            .collect();
        pins.into_iter().map(|i| self.output(node, i)).collect()
    }

    /// Emits a pure node once for the current step.
    fn evaluate(&mut self, id: NodeId) {
        if !self.evaluated.insert(id) {
            return;
        }
        let saved = self.origin;
        let node = self.node(id);
        self.origin = node.origin;
        match &node.def.op {
            NodeOp::Math(op) => {
                // The node's type decides, except for wildcard operands, whose resolved type
                // does (an enum for `math.Equal.enum`). `math.Make.vec3` takes f32s and is a
                // vec3 operation.
                let kind = node
                    .def
                    .pins
                    .iter()
                    .zip(&node.types)
                    .find(|(p, _)| p.dir == PinDir::In && !p.kind.is_exec())
                    .filter(|(p, _)| matches!(p.kind, PinKind::Wildcard(_)))
                    .and_then(|(_, ty)| ty.as_ref().map(TypeDesc::kind))
                    .unwrap_or_else(|| op.ty.kind());
                let func = op.func;
                let mut args = self.value_inputs(id);
                if func == MathFn::MapFind {
                    // What `Value` reads when the key is absent: its type's zero.
                    let node = self.node(id);
                    let ty = node
                        .def
                        .pins
                        .iter()
                        .zip(&node.types)
                        .find(|(p, _)| p.dir == PinDir::Out && p.name == "Value")
                        .and_then(|(_, ty)| ty.clone())
                        .unwrap_or(TypeDesc::Bool);
                    args.push(self.constant(PropertyValue::default_for(&ty)));
                }
                let outs = self.value_outputs(id);
                // Constant inputs make a constant: the node is computed once, here, and its
                // register starts at the result.
                if outs.len() == 1
                    && args.iter().all(|a| matches!(a, Operand::Const(_)))
                    && let Some(constant) = self.fold(func, kind, &args)
                {
                    self.initial.insert(outs[0], constant);
                    self.origin = saved;
                    return;
                }
                self.note_scratch(&outs);
                self.emit(Instr::Math {
                    func,
                    kind,
                    args: args.into_boxed_slice(),
                    outs: outs.into_boxed_slice(),
                });
            }
            NodeOp::MakeArray(_) => {
                let items = self.value_inputs(id).into_boxed_slice();
                let dst = self.output_named(id, "Result");
                self.note_scratch(&[dst]);
                self.emit(Instr::MakeArray { dst, items });
            }
            NodeOp::Struct { op, fields } => {
                let (op, fields) = (*op, Arc::from(fields.as_slice()));
                let args = self.value_inputs(id).into_boxed_slice();
                let outs = self.value_outputs(id).into_boxed_slice();
                self.note_scratch(&outs);
                self.emit(Instr::Struct {
                    op,
                    fields,
                    args,
                    outs,
                });
            }
            NodeOp::Timer { op, .. } => {
                let op = *op;
                let slot = self.pools.variables[crate::registry::TIMERS_VARIABLE];
                let args = self.value_inputs(id).into_boxed_slice();
                let dst = Some(self.output_named(id, "Result"));
                self.emit(Instr::Timer {
                    op,
                    slot,
                    event: 0,
                    args,
                    dst,
                });
            }
            NodeOp::Enum { op, desc } => {
                let (op, desc) = (*op, desc.clone());
                let src = self.value_inputs(id)[0];
                let outs = self.value_outputs(id).into_boxed_slice();
                self.emit(Instr::Enum {
                    op,
                    desc,
                    src,
                    outs,
                });
            }
            NodeOp::Convert { from, to } => {
                let src = self.input_named(id, "Value");
                let dst = self.output_named(id, "Result");
                self.emit(Instr::Convert {
                    from: from.kind(),
                    to: to.kind(),
                    dst,
                    src,
                });
            }
            NodeOp::Flow(FlowOp::Select(count)) => {
                let index = self.input_named(id, "Index");
                let options = (0..*count)
                    .map(|i| self.input_named(id, &format!("Option_{i}")))
                    .collect();
                let dst = self.output_named(id, "Result");
                self.emit(Instr::Select {
                    dst,
                    index,
                    options,
                });
            }
            NodeOp::Flow(FlowOp::Reroute { exec: false }) => {
                let src = self.input_named(id, "In");
                let dst = self.output_named(id, "Out");
                self.emit(Instr::Copy { dst, src });
            }
            NodeOp::GetVariable(name) => {
                let slot = self.pools.variables[name];
                let dst = self.output_named(id, "Value");
                self.emit(Instr::LoadVar { dst, slot });
            }
            NodeOp::GetLocal(name) => {
                let local = self.locals[name];
                let dst = self.output_named(id, "Value");
                self.emit(Instr::Copy {
                    dst,
                    src: Operand::Reg(local),
                });
            }
            NodeOp::GetField { component, field } => {
                let target = self.input_named(id, "Target");
                let dst = self.output_named(id, "Value");
                let component = self.pools.name(component);
                let field = self.pools.name(field);
                self.emit(Instr::GetField {
                    component,
                    field,
                    target,
                    dst,
                });
            }
            NodeOp::Net(query) => {
                let target = match query {
                    NetQuery::IsServer => self.constant(PropertyValue::Entity(0)),
                    _ => self.input_named(id, "Target"),
                };
                let dst = self.output_named(id, "Result");
                self.emit(Instr::Net {
                    query: *query,
                    target,
                    dst,
                });
            }
            op @ (NodeOp::CallSelf(_)
            | NodeOp::CallNative(_)
            | NodeOp::CallComponent { .. }
            | NodeOp::CallLibrary { .. }) => {
                let op = op.clone();
                self.call(id, &op);
            }
            NodeOp::Anim(op) => {
                let op = op.clone();
                self.anim(id, &op);
            }
            // The rest pose is the register's starting value; nothing has to put it there.
            NodeOp::RestPose => {
                self.output_named(id, crate::registry::POSE_OUT);
            }
            other => unreachable!("{other:?} is not a pure operation"),
        }
        self.origin = saved;
    }

    /// A pose node: one host call, the node's own id first, then the arguments its settings
    /// decide, then the values of its pins. The host keeps the node's state under that id.
    fn anim(&mut self, id: NodeId, op: &AnimOp) {
        let origin = self.node(id).origin;
        let section = self.body.section.clone();
        let node_id = self.pools.anim_id(&section, origin, &op.native);
        let mut args = vec![self.constant(PropertyValue::U32(node_id))];
        for value in &op.constants {
            let arg = self.constant(value.clone());
            args.push(arg);
        }
        if let Some(machine) = &op.machine {
            let (poses, conditions) = self.state_machine_arrays(machine);
            args.push(poses);
            args.push(conditions);
        }
        args.extend(self.value_inputs(id));
        let outs: Box<[Reg]> = self.value_outputs(id).into_iter().take(1).collect();
        let name = self.pools.name(&op.native);
        self.emit(Instr::CallNative {
            name,
            args: args.into_boxed_slice(),
            outs,
        });
    }

    /// The two arrays a `State Machine` node passes: every state's pose, in state order, and
    /// every transition's condition, in transition order. Calling all of them every tick is
    /// cheap, because a pose function only builds handles; the host decides which ones the
    /// output pose reaches and evaluates those.
    fn state_machine_arrays(&mut self, machine: &str) -> (Operand, Operand) {
        let machine = self
            .pools
            .state_machines
            .iter()
            .find(|m| m.name == machine)
            .cloned()
            .unwrap_or_default();
        let poses: Vec<Operand> = machine
            .states
            .iter()
            .map(|state| self.call_no_args(&state.pose, true))
            .collect();
        let conditions: Vec<Operand> = machine
            .transitions
            .iter()
            .map(|transition| {
                if transition.condition.is_empty() {
                    // An automatic transition has no condition; the host fires it when the
                    // state's clips finish.
                    self.constant(PropertyValue::Bool(false))
                } else {
                    self.call_no_args(&transition.condition, false)
                }
            })
            .collect();
        let pose_array = self.register(TypeDesc::Array(Box::new(TypeDesc::U32)));
        self.emit(Instr::MakeArray {
            dst: pose_array,
            items: poses.into_boxed_slice(),
        });
        let condition_array = self.register(TypeDesc::Array(Box::new(TypeDesc::Bool)));
        self.emit(Instr::MakeArray {
            dst: condition_array,
            items: conditions.into_boxed_slice(),
        });
        (Operand::Reg(pose_array), Operand::Reg(condition_array))
    }

    /// Calls one of the graph's functions with no arguments for its single output. Validation
    /// has already said the function is there and has the right shape.
    fn call_no_args(&mut self, function: &str, pose: bool) -> Operand {
        let Some(index) = self.pools.functions.get(function).copied() else {
            return if pose {
                Operand::Reg(self.rest_pose())
            } else {
                self.constant(PropertyValue::Bool(false))
            };
        };
        let out = if pose {
            self.slot(SlotType::Pose)
        } else {
            self.register(TypeDesc::Bool)
        };
        self.emit(Instr::Call {
            function: index,
            args: Box::new([]),
            outs: Box::new([out]),
        });
        Operand::Reg(out)
    }

    fn call(&mut self, id: NodeId, op: &NodeOp) {
        match op {
            NodeOp::CallSelf(name) => {
                let args = self.value_inputs(id).into_boxed_slice();
                if let Some(function) = self.pools.functions.get(name).copied() {
                    let outs = self.value_outputs(id).into_boxed_slice();
                    self.emit(Instr::Call {
                        function,
                        args,
                        outs,
                    });
                } else {
                    let event = self.pools.custom_events[name];
                    self.emit(Instr::CallEvent { event, args });
                }
            }
            NodeOp::CallNative(name) => {
                let args = self.value_inputs(id).into_boxed_slice();
                let outs = self.value_outputs(id).into_boxed_slice();
                let name = self.pools.name(name);
                self.emit(Instr::CallNative { name, args, outs });
            }
            NodeOp::CallComponent {
                component,
                function,
            } => {
                let mut args = self.value_inputs(id);
                let target = args.remove(0);
                let outs = self.value_outputs(id).into_boxed_slice();
                let component = self.pools.name(component);
                let function = self.pools.name(function);
                self.emit(Instr::CallComponent {
                    component,
                    function,
                    target,
                    args: args.into_boxed_slice(),
                    outs,
                });
            }
            NodeOp::CallLibrary { library, function } => {
                let args = self.value_inputs(id).into_boxed_slice();
                let outs = self.value_outputs(id).into_boxed_slice();
                let library = self.pools.name(library);
                let function = self.pools.name(function);
                self.emit(Instr::CallLibrary {
                    library,
                    function,
                    args,
                    outs,
                });
            }
            other => unreachable!("{other:?} is not a call"),
        }
    }

    fn next_of(&self, node: NodeId, pin: &str) -> Option<BlockKey> {
        let typed = self.node(node);
        typed.next[typed.pin_index(pin, PinDir::Out)]
    }

    /// The tail for an execution output.
    fn tail(&self, node: NodeId, pin: &str) -> Tail {
        self.next_of(node, pin).map_or(Tail::Ret, Tail::Next)
    }

    /// Emits a jump (or call) to the chain of an execution output, or its end.
    fn branch_to(&mut self, node: NodeId, pin: &str) {
        match self.next_of(node, pin) {
            None => {
                self.emit(Instr::Ret);
            }
            Some(key) => self.jump(key, false),
        }
    }

    fn jump(&mut self, key: BlockKey, call: bool) {
        let target = match self.blocks.get(&key) {
            Some(label) => *label,
            None => {
                self.pending.push(key);
                PLACEHOLDER
            }
        };
        let at = self.emit(if call {
            Instr::CallLocal { target }
        } else {
            Instr::Jump { target }
        });
        if target == PLACEHOLDER {
            self.patches.push((at, key));
        }
    }

    /// Runs the chain of an execution output and comes back (nothing if it isn't wired).
    fn call_chain(&mut self, node: NodeId, pin: &str) {
        if let Some(key) = self.next_of(node, pin) {
            self.jump(key, true);
        }
    }

    /// Compiles the chain starting at `start` (its end when `None`) and every chain it
    /// jumps to that has no code yet.
    pub fn chain(&mut self, start: Option<BlockKey>) {
        let mut next = Some(start);
        while let Some(tail) = next.take() {
            match tail {
                None => {
                    self.emit(Instr::Ret);
                }
                Some(key) if self.blocks.contains_key(&key) => self.jump(key, false),
                Some(key) => {
                    self.blocks.insert(key, self.here());
                    match self.block(key) {
                        Tail::Next(key) => next = Some(Some(key)),
                        Tail::Ret => next = Some(None),
                        Tail::Done => {}
                    }
                    if next.is_some() {
                        continue;
                    }
                }
            }
            while let Some(key) = self.pending.pop() {
                if !self.blocks.contains_key(&key) {
                    next = Some(Some(key));
                    break;
                }
            }
        }
    }

    /// Where the debugger can stop, and the registers of top-level nodes' output pins.
    pub fn debug_info(&self) -> (Vec<(Label, Origin)>, Vec<PinSlot>) {
        let mut stops: Vec<(Label, Origin)> = self
            .blocks
            .iter()
            .filter(|(_, label)| (label.0 as usize) < self.code.len())
            .map(|((node, _), label)| (*label, self.node(*node).origin))
            .collect();
        stops.sort_by_key(|(label, _)| *label);
        stops.dedup_by_key(|(label, _)| *label);
        let pins = self
            .outputs
            .iter()
            .filter_map(|((node, pin), reg)| {
                let typed = self.node(*node);
                (typed.origin.inner.is_none()).then(|| PinSlot {
                    node: typed.origin.node,
                    pin: typed.def.pins[*pin].name.clone(),
                    reg: *reg,
                })
            })
            .collect();
        (stops, pins)
    }

    /// Fills in jumps to blocks placed after the jump.
    pub fn patch(&mut self) {
        for (at, key) in std::mem::take(&mut self.patches) {
            let label = self.blocks[&key];
            match &mut self.code[at] {
                Instr::Jump { target } | Instr::CallLocal { target } => *target = label,
                _ => unreachable!("only jumps are patched"),
            }
        }
    }

    /// The code of one execution input of an impure node.
    fn block(&mut self, (id, pin): BlockKey) -> Tail {
        self.evaluated.clear();
        self.compiled.insert(id);
        let node = self.node(id);
        self.origin = node.origin;
        let pin_name = node.def.pins[pin].name.as_str();
        match &node.def.op {
            NodeOp::Flow(flow) => self.flow(id, pin_name, flow),
            NodeOp::Latent(latent) => self.latent(id, latent),
            NodeOp::FunctionReturn => {
                let values = self.value_inputs(id).into_boxed_slice();
                self.emit(Instr::Return { values });
                Tail::Done
            }
            NodeOp::Emit(name) => {
                let event = self.pools.name(name);
                let args = self.value_inputs(id).into_boxed_slice();
                self.emit(Instr::Emit { event, args });
                self.tail(id, "then")
            }
            NodeOp::Bind {
                bind,
                component,
                event,
                handler,
            } => {
                let bind = *bind;
                let component = self.pools.name(component);
                let event = self.pools.name(event);
                let handler = self.pools.name(handler);
                let source = self.input_named(id, "Target");
                self.emit(Instr::Bind {
                    bind,
                    source,
                    component,
                    event,
                    handler,
                });
                self.tail(id, "then")
            }
            NodeOp::Timer { op, event } => {
                let op = *op;
                let slot = self.pools.variables[crate::registry::TIMERS_VARIABLE];
                let event = event
                    .as_ref()
                    .map_or(0, |name| self.pools.custom_events[name]);
                let args = self.value_inputs(id).into_boxed_slice();
                let dst = (op == TimerOp::Set).then(|| self.output_named(id, "Handle"));
                self.emit(Instr::Timer {
                    op,
                    slot,
                    event,
                    args,
                    dst,
                });
                self.tail(id, "then")
            }
            NodeOp::Random { func, stream } => {
                let func = *func;
                let slot = self.pools.variables[stream];
                let state = self.register(TypeDesc::U64);
                self.emit(Instr::LoadVar { dst: state, slot });
                let mut args = vec![Operand::Reg(state)];
                args.extend(self.value_inputs(id));
                let result = self.output_named(id, "Result");
                self.emit(Instr::Math {
                    func,
                    kind: PropertyType::U64,
                    args: args.into_boxed_slice(),
                    outs: Box::new([result, state]),
                });
                self.emit(Instr::StoreVar {
                    slot,
                    src: Operand::Reg(state),
                });
                self.tail(id, "then")
            }
            NodeOp::SetVariable(name) => {
                let src = self.input_named(id, "Value");
                let slot = self.pools.variables[name];
                self.emit(Instr::StoreVar { slot, src });
                self.pass_through(id, src);
                self.tail(id, "then")
            }
            NodeOp::SetLocal(name) => {
                let src = self.input_named(id, "Value");
                let local = self.locals[name];
                self.emit(Instr::Copy { dst: local, src });
                self.pass_through(id, src);
                self.tail(id, "then")
            }
            NodeOp::SetField { component, field } => {
                let target = self.input_named(id, "Target");
                let src = self.input_named(id, "Value");
                let component = self.pools.name(component);
                let field = self.pools.name(field);
                self.emit(Instr::SetField {
                    component,
                    field,
                    target,
                    src,
                });
                self.pass_through(id, src);
                self.tail(id, "then")
            }
            NodeOp::Net(query) => {
                let target = self.input_named(id, "Target");
                let dst = self.register(TypeDesc::Bool);
                self.emit(Instr::Net {
                    query: *query,
                    target,
                    dst,
                });
                let jump = self.emit(Instr::JumpIfNot {
                    cond: Operand::Reg(dst),
                    target: PLACEHOLDER,
                });
                self.branch_to(id, "Authority");
                self.land(jump);
                self.tail(id, "Remote")
            }
            NodeOp::CallRpc {
                component,
                function,
            } => {
                let mut args = self.value_inputs(id);
                let target = if component.is_some() {
                    args.remove(0)
                } else {
                    self.constant(PropertyValue::Entity(0))
                };
                let local = match component {
                    Some(_) => None,
                    None => match self.pools.functions.get(function) {
                        Some(index) => Some(LocalCall::Function(*index)),
                        None => self
                            .pools
                            .custom_events
                            .get(function)
                            .map(|e| LocalCall::Event(*e)),
                    },
                };
                let component = component.as_ref().map(|c| self.pools.name(c));
                let function = self.pools.name(function);
                self.emit(Instr::CallRpc {
                    component,
                    function,
                    target,
                    args: args.into_boxed_slice(),
                    local,
                });
                self.tail(id, "then")
            }
            op @ (NodeOp::CallSelf(_)
            | NodeOp::CallNative(_)
            | NodeOp::CallComponent { .. }
            | NodeOp::CallLibrary { .. }) => {
                let op = op.clone();
                self.call(id, &op);
                self.tail(id, "then")
            }
            // `Output Pose`: the end of an animation graph's one chain.
            NodeOp::Anim(op) => {
                let op = op.clone();
                self.anim(id, &op);
                Tail::Ret
            }
            other => unreachable!("{other:?} has no execution input"),
        }
    }

    fn flow(&mut self, id: NodeId, pin: &str, flow: &FlowOp) -> Tail {
        let bool_const = |this: &mut Self, b| this.constant(PropertyValue::Bool(b));
        match flow {
            FlowOp::Branch => {
                let cond = self.input_named(id, "Condition");
                let jump = self.emit(Instr::JumpIfNot {
                    cond,
                    target: PLACEHOLDER,
                });
                self.branch_to(id, "True");
                self.land(jump);
                self.tail(id, "False")
            }
            FlowOp::Sequence(count) => {
                for i in 0..count.saturating_sub(1) {
                    self.call_chain(id, &format!("then_{i}"));
                }
                self.tail(id, &format!("then_{}", count.saturating_sub(1)))
            }
            FlowOp::ForLoop => {
                let first = self.input_named(id, "First");
                let last = self.input_named(id, "Last");
                let index = self.output_named(id, "Index");
                let done = self.register(TypeDesc::Bool);
                self.emit(Instr::Copy {
                    dst: index,
                    src: first,
                });
                let head = self.here();
                self.emit(Instr::Math {
                    func: MathFn::Greater,
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), last]),
                    outs: Box::new([done]),
                });
                let exit = self.emit(Instr::JumpIf {
                    cond: Operand::Reg(done),
                    target: PLACEHOLDER,
                });
                self.call_chain(id, "LoopBody");
                let one = self.constant(PropertyValue::I32(1));
                self.emit(Instr::Math {
                    func: MathFn::Add,
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), one]),
                    outs: Box::new([index]),
                });
                self.emit(Instr::Jump { target: head });
                self.land(exit);
                self.tail(id, "Completed")
            }
            FlowOp::ForLoopWithBreak | FlowOp::ForEachWithBreak if pin == "Break" => {
                let broken = self.state(id, "broken", TypeDesc::Bool);
                let yes = bool_const(self, true);
                self.emit(Instr::Copy {
                    dst: broken,
                    src: yes,
                });
                Tail::Ret
            }
            FlowOp::ForLoopWithBreak => {
                let broken = self.state(id, "broken", TypeDesc::Bool);
                let no = bool_const(self, false);
                self.emit(Instr::Copy {
                    dst: broken,
                    src: no,
                });
                let first = self.input_named(id, "First");
                let last = self.input_named(id, "Last");
                let index = self.output_named(id, "Index");
                let done = self.register(TypeDesc::Bool);
                self.emit(Instr::Copy {
                    dst: index,
                    src: first,
                });
                let head = self.here();
                self.emit(Instr::Math {
                    func: MathFn::Greater,
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), last]),
                    outs: Box::new([done]),
                });
                let exit = self.emit(Instr::JumpIf {
                    cond: Operand::Reg(done),
                    target: PLACEHOLDER,
                });
                self.call_chain(id, "LoopBody");
                let stop = self.emit(Instr::JumpIf {
                    cond: Operand::Reg(broken),
                    target: PLACEHOLDER,
                });
                let one = self.constant(PropertyValue::I32(1));
                self.emit(Instr::Math {
                    func: MathFn::Add,
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), one]),
                    outs: Box::new([index]),
                });
                self.emit(Instr::Jump { target: head });
                self.land(exit);
                self.land(stop);
                self.tail(id, "Completed")
            }
            FlowOp::ForEachWithBreak | FlowOp::ReverseForEach => {
                let reverse = matches!(flow, FlowOp::ReverseForEach);
                // Only the loop with a `Break` input has a flag to clear and test.
                let broken = if reverse {
                    None
                } else {
                    let broken = self.state(id, "broken", TypeDesc::Bool);
                    let no = bool_const(self, false);
                    self.emit(Instr::Copy {
                        dst: broken,
                        src: no,
                    });
                    Some(broken)
                };
                let array = self.input_named(id, "Array");
                let index = self.output_named(id, "Index");
                let element = self.output_named(id, "Element");
                let len = self.register(TypeDesc::I32);
                let more = self.register(TypeDesc::Bool);
                self.emit(Instr::ArrayLen { dst: len, array });
                let one = self.constant(PropertyValue::I32(1));
                let zero = self.constant(PropertyValue::I32(0));
                if reverse {
                    self.emit(Instr::Math {
                        func: MathFn::Subtract,
                        kind: PropertyType::I32,
                        args: Box::new([Operand::Reg(len), one]),
                        outs: Box::new([index]),
                    });
                } else {
                    self.emit(Instr::Copy {
                        dst: index,
                        src: zero,
                    });
                }
                let head = self.here();
                self.emit(Instr::Math {
                    func: if reverse {
                        MathFn::GreaterEqual
                    } else {
                        MathFn::Less
                    },
                    kind: PropertyType::I32,
                    args: Box::new(if reverse {
                        [Operand::Reg(index), zero]
                    } else {
                        [Operand::Reg(index), Operand::Reg(len)]
                    }),
                    outs: Box::new([more]),
                });
                let exit = self.emit(Instr::JumpIfNot {
                    cond: Operand::Reg(more),
                    target: PLACEHOLDER,
                });
                self.emit(Instr::ArrayGet {
                    dst: element,
                    array,
                    index: Operand::Reg(index),
                });
                self.call_chain(id, "LoopBody");
                let stop = broken.map(|broken| {
                    self.emit(Instr::JumpIf {
                        cond: Operand::Reg(broken),
                        target: PLACEHOLDER,
                    })
                });
                self.emit(Instr::Math {
                    func: if reverse {
                        MathFn::Subtract
                    } else {
                        MathFn::Add
                    },
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), one]),
                    outs: Box::new([index]),
                });
                self.emit(Instr::Jump { target: head });
                self.land(exit);
                if let Some(stop) = stop {
                    self.land(stop);
                }
                self.tail(id, "Completed")
            }
            FlowOp::ForEach | FlowOp::ForEachEnum(_) => {
                let array = match flow {
                    FlowOp::ForEachEnum(desc) => self.constant(PropertyValue::Array(
                        desc.values
                            .iter()
                            .map(|(_, v)| PropertyValue::Enum(*v))
                            .collect(),
                    )),
                    _ => self.input_named(id, "Array"),
                };
                let index = self.output_named(id, "Index");
                let element = self.output_named(id, "Element");
                let len = self.register(TypeDesc::I32);
                let more = self.register(TypeDesc::Bool);
                self.emit(Instr::ArrayLen { dst: len, array });
                let zero = self.constant(PropertyValue::I32(0));
                self.emit(Instr::Copy {
                    dst: index,
                    src: zero,
                });
                let head = self.here();
                self.emit(Instr::Math {
                    func: MathFn::Less,
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), Operand::Reg(len)]),
                    outs: Box::new([more]),
                });
                let exit = self.emit(Instr::JumpIfNot {
                    cond: Operand::Reg(more),
                    target: PLACEHOLDER,
                });
                self.emit(Instr::ArrayGet {
                    dst: element,
                    array,
                    index: Operand::Reg(index),
                });
                self.call_chain(id, "LoopBody");
                let one = self.constant(PropertyValue::I32(1));
                self.emit(Instr::Math {
                    func: MathFn::Add,
                    kind: PropertyType::I32,
                    args: Box::new([Operand::Reg(index), one]),
                    outs: Box::new([index]),
                });
                self.emit(Instr::Jump { target: head });
                self.land(exit);
                self.tail(id, "Completed")
            }
            FlowOp::While { max_iterations } => {
                let counter = self.register(TypeDesc::U32);
                let zero = self.constant(PropertyValue::U32(0));
                self.emit(Instr::Copy {
                    dst: counter,
                    src: zero,
                });
                let head = self.here();
                // The condition is evaluated afresh for every iteration.
                self.evaluated.clear();
                let cond = self.input_named(id, "Condition");
                let exit = self.emit(Instr::JumpIfNot {
                    cond,
                    target: PLACEHOLDER,
                });
                self.emit(Instr::LoopGuard {
                    counter,
                    max: *max_iterations,
                });
                self.call_chain(id, "LoopBody");
                self.emit(Instr::Jump { target: head });
                self.land(exit);
                self.tail(id, "Completed")
            }
            FlowOp::Gate => {
                let open = self.state(id, "open", TypeDesc::Bool);
                self.init_once(id, |this| {
                    let closed = this.input_named(id, "StartClosed");
                    this.emit(Instr::Math {
                        func: MathFn::Not,
                        kind: PropertyType::Bool,
                        args: Box::new([closed]),
                        outs: Box::new([open]),
                    });
                });
                match pin {
                    "Enter" => {
                        let jump = self.emit(Instr::JumpIf {
                            cond: Operand::Reg(open),
                            target: PLACEHOLDER,
                        });
                        self.emit(Instr::Ret);
                        self.land(jump);
                        self.tail(id, "Exit")
                    }
                    "Open" | "Close" => {
                        let src = bool_const(self, pin == "Open");
                        self.emit(Instr::Copy { dst: open, src });
                        Tail::Ret
                    }
                    _ => {
                        self.emit(Instr::Math {
                            func: MathFn::Not,
                            kind: PropertyType::Bool,
                            args: Box::new([Operand::Reg(open)]),
                            outs: Box::new([open]),
                        });
                        Tail::Ret
                    }
                }
            }
            FlowOp::DoOnce => {
                let done = self.state(id, "done", TypeDesc::Bool);
                self.init_once(id, |this| {
                    let closed = this.input_named(id, "StartClosed");
                    this.emit(Instr::Copy {
                        dst: done,
                        src: closed,
                    });
                });
                if pin == "Reset" {
                    let src = bool_const(self, false);
                    self.emit(Instr::Copy { dst: done, src });
                    return Tail::Ret;
                }
                let jump = self.emit(Instr::JumpIfNot {
                    cond: Operand::Reg(done),
                    target: PLACEHOLDER,
                });
                self.emit(Instr::Ret);
                self.land(jump);
                let src = bool_const(self, true);
                self.emit(Instr::Copy { dst: done, src });
                self.tail(id, "Completed")
            }
            FlowOp::FlipFlop => {
                let is_a = self.output_named(id, "IsA");
                self.emit(Instr::Math {
                    func: MathFn::Not,
                    kind: PropertyType::Bool,
                    args: Box::new([Operand::Reg(is_a)]),
                    outs: Box::new([is_a]),
                });
                let jump = self.emit(Instr::JumpIfNot {
                    cond: Operand::Reg(is_a),
                    target: PLACEHOLDER,
                });
                self.branch_to(id, "A");
                self.land(jump);
                self.tail(id, "B")
            }
            FlowOp::SwitchInt(_) | FlowOp::SwitchString(_) | FlowOp::SwitchEnum(_) => {
                let value = self.input_named(id, "Selection");
                let cases: Vec<(String, PropertyValue)> = match flow {
                    FlowOp::SwitchInt(cases) => cases
                        .iter()
                        .map(|c| (c.to_string(), PropertyValue::I32(*c)))
                        .collect(),
                    FlowOp::SwitchString(cases) => cases
                        .iter()
                        .map(|c| (c.clone(), PropertyValue::String(c.clone())))
                        .collect(),
                    FlowOp::SwitchEnum(desc) => desc
                        .values
                        .iter()
                        .map(|(n, v)| (n.clone(), PropertyValue::Enum(*v)))
                        .collect(),
                    _ => unreachable!(),
                };
                let consts: Vec<ConstId> = cases
                    .iter()
                    .map(|(_, v)| self.pools.constant(v.clone()))
                    .collect();
                let switch = self.emit(Instr::Switch {
                    value,
                    cases: consts.iter().map(|c| (*c, PLACEHOLDER)).collect(),
                    default: PLACEHOLDER,
                });
                let mut labels = Vec::new();
                for (name, _) in &cases {
                    labels.push(self.here());
                    self.branch_to(id, name);
                }
                let default = self.here();
                let Instr::Switch {
                    cases: slots,
                    default: slot,
                    ..
                } = &mut self.code[switch]
                else {
                    unreachable!()
                };
                for ((_, target), label) in slots.iter_mut().zip(labels) {
                    *target = label;
                }
                *slot = default;
                self.tail(id, "Default")
            }
            FlowOp::MultiGate(count) => {
                let count = *count;
                let fired = self.state(id, "fired", TypeDesc::U64);
                let next = self.state(id, "next", TypeDesc::I32);
                let stream = self.state(id, "stream", TypeDesc::U64);
                let unset = self.constant(PropertyValue::I32(-1));
                if pin == "Reset" {
                    let none = self.constant(PropertyValue::U64(0));
                    self.emit(Instr::Copy {
                        dst: fired,
                        src: none,
                    });
                    self.emit(Instr::Copy {
                        dst: next,
                        src: unset,
                    });
                    return Tail::Ret;
                }
                self.init_once(id, |this| {
                    this.emit(Instr::Copy {
                        dst: next,
                        src: unset,
                    });
                });
                let random = self.input_named(id, "IsRandom");
                let looped = self.input_named(id, "Loop");
                let start = self.input_named(id, "StartIndex");
                let pick = self.register(TypeDesc::I32);
                self.emit(Instr::MultiGate {
                    count: count as u8,
                    fired,
                    next,
                    stream,
                    random,
                    looped,
                    start,
                    dst: pick,
                });
                let consts: Vec<ConstId> = (0..count)
                    .map(|i| self.pools.constant(PropertyValue::I32(i as i32)))
                    .collect();
                let switch = self.emit(Instr::Switch {
                    value: Operand::Reg(pick),
                    cases: consts.iter().map(|c| (*c, PLACEHOLDER)).collect(),
                    default: PLACEHOLDER,
                });
                let mut labels = Vec::new();
                for i in 0..count {
                    labels.push(self.here());
                    self.branch_to(id, &format!("Out_{i}"));
                }
                let default = self.here();
                self.emit(Instr::Ret);
                let Instr::Switch {
                    cases: slots,
                    default: slot,
                    ..
                } = &mut self.code[switch]
                else {
                    unreachable!()
                };
                for ((_, target), label) in slots.iter_mut().zip(labels) {
                    *target = label;
                }
                *slot = default;
                Tail::Done
            }
            FlowOp::Reroute { .. } => self.tail(id, "Out"),
            FlowOp::Select(_) => unreachable!("Select is pure"),
        }
    }

    /// Runs `init` the first time the node runs.
    fn init_once(&mut self, id: NodeId, init: impl FnOnce(&mut Self)) {
        let ready = self.state(id, "ready", TypeDesc::Bool);
        let skip = self.emit(Instr::JumpIf {
            cond: Operand::Reg(ready),
            target: PLACEHOLDER,
        });
        // Pure nodes evaluated here run only the first time, so they don't count as
        // evaluated for the rest of the node.
        let evaluated = self.evaluated.clone();
        init(self);
        self.evaluated = evaluated;
        let yes = self.constant(PropertyValue::Bool(true));
        self.emit(Instr::Copy {
            dst: ready,
            src: yes,
        });
        self.land(skip);
    }

    fn latent(&mut self, id: NodeId, latent: &LatentOp) -> Tail {
        match latent {
            LatentOp::Delay => {
                let seconds = self.input_named(id, "Duration");
                self.emit(Instr::WaitSeconds { seconds });
                self.tail(id, "then")
            }
            LatentOp::RetriggerableDelay => {
                let seconds = self.input_named(id, "Duration");
                self.emit(Instr::WaitSecondsRetrigger { seconds });
                self.tail(id, "then")
            }
            LatentOp::WaitUntil => {
                // Asked at once, then once per fixed tick, with its pure inputs evaluated
                // afresh each time.
                let head = self.here();
                self.evaluated.clear();
                let cond = self.input_named(id, "Condition");
                let done = self.emit(Instr::JumpIf {
                    cond,
                    target: PLACEHOLDER,
                });
                self.emit(Instr::WaitFixedTick);
                self.emit(Instr::Jump { target: head });
                self.land(done);
                self.tail(id, "then")
            }
            LatentOp::NextTick => {
                self.emit(Instr::WaitTick);
                self.tail(id, "then")
            }
            LatentOp::Tween => self.tween(id),
            LatentOp::Native(name) => self.latent_native(id, name),
        }
    }

    /// A latent engine function. The arguments are held in registers of their own, so every
    /// poll sees the values the call started with; then the host starts the call, and the
    /// node asks once a tick (after the first wait, like every latent node) whether it is
    /// done. A run that reaches the node while it already waits ends there, as a second run
    /// reaching a pending Delay does, and starts nothing.
    fn latent_native(&mut self, id: NodeId, name: &str) -> Tail {
        let busy = self.state(id, "busy", TypeDesc::Bool);
        let free = self.emit(Instr::JumpIfNot {
            cond: Operand::Reg(busy),
            target: PLACEHOLDER,
        });
        self.emit(Instr::Return {
            values: Box::new([]),
        });
        self.land(free);
        let types: Vec<TypeDesc> = {
            let node = self.node(id);
            node.def
                .pins
                .iter()
                .enumerate()
                .filter(|(_, p)| p.dir == PinDir::In && !p.kind.is_exec())
                .map(|(i, _)| node.types[i].clone().unwrap_or(TypeDesc::Bool))
                .collect()
        };
        let inputs = self.value_inputs(id);
        let mut held = Vec::with_capacity(inputs.len());
        for (src, ty) in inputs.into_iter().zip(types) {
            let dst = self.register(ty);
            self.emit(Instr::Copy { dst, src });
            held.push(Operand::Reg(dst));
        }
        let handle = self.register(TypeDesc::U64);
        let start = self.pools.name(name);
        self.emit(Instr::CallNative {
            name: start,
            args: held.clone().into_boxed_slice(),
            outs: Box::new([handle]),
        });
        let yes = self.constant(PropertyValue::Bool(true));
        self.emit(Instr::Copy {
            dst: busy,
            src: yes,
        });
        let done = self.register(TypeDesc::Bool);
        let ok = self.register(TypeDesc::Bool);
        let mut outs = vec![done, ok];
        outs.extend(self.value_outputs(id));
        let mut args = vec![Operand::Reg(handle)];
        args.extend(held);
        let poll = self.pools.name(&crate::registry::latent_poll_name(name));
        let head = self.here();
        self.emit(Instr::WaitTick);
        self.emit(Instr::CallNative {
            name: poll,
            args: args.into_boxed_slice(),
            outs: outs.into_boxed_slice(),
        });
        self.emit(Instr::JumpIfNot {
            cond: Operand::Reg(done),
            target: head,
        });
        let no = self.constant(PropertyValue::Bool(false));
        self.emit(Instr::Copy { dst: busy, src: no });
        let failed = self.emit(Instr::JumpIfNot {
            cond: Operand::Reg(ok),
            target: PLACEHOLDER,
        });
        self.branch_to(id, "Completed");
        self.land(failed);
        self.tail(id, "Failed")
    }

    fn tween(&mut self, id: NodeId) -> Tail {
        let f32_const = |this: &mut Self, v: f32| this.constant(PropertyValue::F32(v));
        let value_ty = self.node(id).types[self.node(id).pin_index("Value", PinDir::Out)]
            .clone()
            .unwrap_or(TypeDesc::F32);
        let from_in = self.input_named(id, "From");
        let to_in = self.input_named(id, "To");
        let duration_in = self.input_named(id, "Duration");
        // A linear curve (the default) emits nothing, so a graph written before the pin
        // existed compiles to the code it always did.
        let ease_pin = self.node(id).pin_index("Ease", PinDir::In);
        let linear = match &self.node(id).inputs[ease_pin] {
            Input::None => true,
            Input::Const(PropertyValue::Enum(curve) | PropertyValue::I32(curve)) => *curve == 0,
            _ => false,
        };
        let ease_in = (!linear).then(|| self.input_named(id, "Ease"));
        let from = self.register(value_ty.clone());
        let to = self.register(value_ty.clone());
        let duration = self.register(TypeDesc::F32);
        let time = self.register(TypeDesc::F32);
        let elapsed = self.register(TypeDesc::F32);
        let ratio = self.register(TypeDesc::F32);
        let running = self.register(TypeDesc::Bool);
        let alpha = self.output_named(id, "Alpha");
        let value = self.output_named(id, "Value");
        self.emit(Instr::Copy {
            dst: from,
            src: from_in,
        });
        self.emit(Instr::Copy {
            dst: to,
            src: to_in,
        });
        // A zero duration finishes on the first tick instead of dividing by zero.
        let tiny = f32_const(self, 1e-6);
        self.emit(Instr::Math {
            func: MathFn::Max,
            kind: PropertyType::F32,
            args: Box::new([duration_in, tiny]),
            outs: Box::new([duration]),
        });
        let zero = f32_const(self, 0.0);
        self.emit(Instr::Copy {
            dst: time,
            src: zero,
        });
        let head = self.here();
        self.emit(Instr::WaitTick);
        self.emit(Instr::WaitElapsed { dst: elapsed });
        self.emit(Instr::Math {
            func: MathFn::Add,
            kind: PropertyType::F32,
            args: Box::new([Operand::Reg(time), Operand::Reg(elapsed)]),
            outs: Box::new([time]),
        });
        self.emit(Instr::Math {
            func: MathFn::Divide,
            kind: PropertyType::F32,
            args: Box::new([Operand::Reg(time), Operand::Reg(duration)]),
            outs: Box::new([ratio]),
        });
        let one = f32_const(self, 1.0);
        self.emit(Instr::Math {
            func: MathFn::Clamp,
            kind: PropertyType::F32,
            args: Box::new([Operand::Reg(ratio), zero, one]),
            outs: Box::new([alpha]),
        });
        // The value follows the curve (linear by default, which leaves the alpha as it is);
        // the alpha output and the finish test stay on the time.
        let eased = match ease_in {
            Some(ease_in) => {
                let eased = self.register(TypeDesc::F32);
                self.emit(Instr::Math {
                    func: MathFn::Ease,
                    kind: PropertyType::F32,
                    args: Box::new([Operand::Reg(alpha), ease_in]),
                    outs: Box::new([eased]),
                });
                eased
            }
            None => alpha,
        };
        let blend_alpha = if value_ty == TypeDesc::F64 {
            let wide = self.register(TypeDesc::F64);
            self.emit(Instr::Convert {
                from: PropertyType::F32,
                to: PropertyType::F64,
                dst: wide,
                src: Operand::Reg(eased),
            });
            Operand::Reg(wide)
        } else {
            Operand::Reg(eased)
        };
        self.emit(Instr::Math {
            func: if value_ty == TypeDesc::Quat {
                MathFn::Slerp
            } else {
                MathFn::Lerp
            },
            kind: value_ty.kind(),
            args: Box::new([Operand::Reg(from), Operand::Reg(to), blend_alpha]),
            outs: Box::new([value]),
        });
        self.call_chain(id, "Update");
        self.emit(Instr::Math {
            func: MathFn::Less,
            kind: PropertyType::F32,
            args: Box::new([Operand::Reg(alpha), one]),
            outs: Box::new([running]),
        });
        self.emit(Instr::JumpIf {
            cond: Operand::Reg(running),
            target: head,
        });
        self.tail(id, "Finished")
    }

    /// Errors for impure nodes that never run but whose outputs are read, and warnings for
    /// the other impure nodes that never run.
    pub fn report_unreached(&self, diagnostics: &mut Vec<Diagnostic>) {
        for (id, node) in &self.body.nodes {
            if !matches!(node.def.kind, NodeKind::Impure | NodeKind::Latent)
                || self.compiled.contains(id)
            {
                continue;
            }
            let at = Location::section(self.body.section.clone()).node(node.origin.node);
            let inner = node
                .origin
                .inner
                .map(|i| format!(" (node {i} inside the macro)"))
                .unwrap_or_default();
            // An animation graph with an Output Pose nothing reaches produces no pose at all,
            // which is a broken animator rather than a stray node.
            if matches!(&node.def.op, NodeOp::Anim(op) if op.native == crate::registry::OUTPUT_NATIVE)
            {
                diagnostics.push(Diagnostic::error(
                    at,
                    "no execution wire reaches Output Pose, so the graph produces no pose",
                ));
                continue;
            }
            match self.read.get(id) {
                Some((reader, pin)) => diagnostics.push(Diagnostic::error(
                    at,
                    format!(
                        "`{}` never runs, but node {} reads its output into `{pin}`{inner}",
                        node.def.title, self.body.nodes[reader].origin.node,
                    ),
                )),
                None => diagnostics.push(Diagnostic::warning(
                    at,
                    format!(
                        "`{}` never runs: no execution wire reaches it{inner}",
                        node.def.title
                    ),
                )),
            }
        }
    }

    pub fn set_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }

    /// Starts a function's local at its default value.
    pub fn emit_local_default(&mut self, reg: Reg, value: PropertyValue) {
        let src = self.constant(value);
        self.emit(Instr::Copy { dst: reg, src });
    }

    /// Ends a body that has no code otherwise.
    pub fn emit_end(&mut self) {
        self.emit(Instr::Ret);
    }
}

/// Errors for cycles among pure nodes, which have no order to evaluate in.
pub(super) fn pure_cycles(body: &TypedBody, diagnostics: &mut Vec<Diagnostic>) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    let pure_sources = |id: NodeId| -> Vec<NodeId> {
        body.nodes[&id]
            .inputs
            .iter()
            .filter_map(|i| match i {
                Input::Link { node, .. } if body.nodes[node].def.kind == NodeKind::Pure => {
                    Some(*node)
                }
                _ => None,
            })
            .collect()
    };
    let mut marks: BTreeMap<NodeId, Mark> = BTreeMap::new();
    let mut found = false;
    for start in body.nodes.keys().copied() {
        if body.nodes[&start].def.kind != NodeKind::Pure || marks.contains_key(&start) {
            continue;
        }
        // Iterative depth-first search keeping the path for the message.
        let mut path: Vec<(NodeId, Vec<NodeId>)> = vec![(start, pure_sources(start))];
        marks.insert(start, Mark::Visiting);
        while let Some((node, sources)) = path.last_mut() {
            let node = *node;
            match sources.pop() {
                Some(next) => match marks.get(&next) {
                    None => {
                        marks.insert(next, Mark::Visiting);
                        let next_sources = pure_sources(next);
                        path.push((next, next_sources));
                    }
                    Some(Mark::Visiting) => {
                        let from = path.iter().position(|(n, _)| *n == next).unwrap_or(0);
                        let mut cycle: Vec<String> = path[from..]
                            .iter()
                            .map(|(n, _)| body.nodes[n].origin.node.to_string())
                            .collect();
                        cycle.push(body.nodes[&next].origin.node.to_string());
                        diagnostics.push(Diagnostic::error(
                            Location::section(body.section.clone())
                                .node(body.nodes[&next].origin.node),
                            format!(
                                "pure nodes feed each other in a cycle: {}",
                                cycle.join(" -> ")
                            ),
                        ));
                        found = true;
                    }
                    Some(Mark::Done) => {}
                },
                None => {
                    marks.insert(node, Mark::Done);
                    path.pop();
                }
            }
        }
    }
    found
}

/// Event param registers and outputs for an entry node, in pin order.
pub(super) fn entry_outputs(codegen: &mut Codegen<'_>, node: NodeId) -> Vec<Reg> {
    let pins: Vec<usize> = codegen.body.nodes[&node]
        .def
        .pins
        .iter()
        .enumerate()
        .filter(|(_, p)| p.dir == PinDir::Out && !matches!(p.kind, PinKind::Exec))
        .map(|(i, _)| i)
        .collect();
    pins.into_iter().map(|i| codegen.output(node, i)).collect()
}

/// The event op of an entry node, if it is an event.
pub(super) fn event_op(node: &TypedNode) -> Option<&EventOp> {
    match &node.def.op {
        NodeOp::Event(op) => Some(op),
        _ => None,
    }
}

impl Codegen<'_> {
    /// The execution output an entry node continues with.
    pub fn entry_next(&self, node: NodeId) -> Option<BlockKey> {
        let typed = self.node(node);
        typed
            .def
            .pins
            .iter()
            .position(|p| p.dir == PinDir::Out && p.kind.is_exec())
            .and_then(|i| typed.next[i])
    }
}
