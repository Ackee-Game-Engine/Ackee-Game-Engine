//! The compiler's output: register bytecode the VM runs.
//!
//! A [`CompiledGraph`] holds one [`Body`] per event graph and per function. Event graphs work
//! like Unreal's ubergraph: every event of the graph is an entry point into the same body,
//! and the body's registers belong to the instance, so a node can read what a node run by an
//! earlier event left behind. A function's registers live for one call.
//!
//! Execution follows execution wires as jumps. Nodes that run several chains in turn
//! (Sequence, loop bodies) [`Instr::CallLocal`] them; a chain that runs out of wires
//! [`Instr::Ret`]urns to whoever called it, and ends the event or call when nothing did.

use std::fmt;
use std::sync::Arc;

use ackee_reflect::{EnumDesc, PropertyType, PropertyValue, TypeDesc};

use crate::asset::{NodeId, StateMachine};
use crate::diagnostic::Section;
use crate::registry::{EnumOp, EventOp, MathFn, NetQuery, StructOp, TimerOp};

/// What a register or a function output holds. Nearly everything is a reflected value; a
/// pose is a handle into the host's arena, which reflection has no type for.
#[derive(Debug, Clone, PartialEq)]
pub enum SlotType {
    Value(TypeDesc),
    /// Starts at the rest pose, handle 0.
    Pose,
}

impl SlotType {
    pub fn value(&self) -> Option<&TypeDesc> {
        match self {
            Self::Value(ty) => Some(ty),
            Self::Pose => None,
        }
    }

    pub const fn is_pose(&self) -> bool {
        matches!(self, Self::Pose)
    }
}

impl From<TypeDesc> for SlotType {
    fn from(ty: TypeDesc) -> Self {
        Self::Value(ty)
    }
}

impl fmt::Display for SlotType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(ty) => ty.fmt(f),
            Self::Pose => f.write_str(crate::types::POSE),
        }
    }
}

/// A register of a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Reg(pub u16);

/// An index into [`CompiledGraph::constants`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConstId(pub u32);

/// An instruction index within a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Label(pub u32);

/// An index into [`CompiledGraph::names`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NameId(pub u32);

/// Where an instruction reads a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operand {
    Reg(Reg),
    Const(ConstId),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Instr {
    Copy {
        dst: Reg,
        src: Operand,
    },
    /// A math operation on values of kind `kind` (the first operand's).
    Math {
        func: MathFn,
        kind: PropertyType,
        args: Box<[Operand]>,
        outs: Box<[Reg]>,
    },
    Convert {
        from: PropertyType,
        to: PropertyType,
        dst: Reg,
        src: Operand,
    },
    /// The option at `index` (clamped to the options).
    Select {
        dst: Reg,
        index: Operand,
        options: Box<[Operand]>,
    },
    ArrayLen {
        dst: Reg,
        array: Operand,
    },
    /// Gathers values into an array, for a host call that takes one (a state machine's poses
    /// and conditions).
    MakeArray {
        dst: Reg,
        items: Box<[Operand]>,
    },
    ArrayGet {
        dst: Reg,
        array: Operand,
        index: Operand,
    },
    /// A struct built from `fields` (`Make`: `args` are their values, `outs` the struct),
    /// taken apart (`Break`: `args` is the struct, `outs` the fields) or changed
    /// (`SetMembers`: the struct, then the fields' new values).
    Struct {
        op: StructOp,
        fields: Arc<[String]>,
        args: Box<[Operand]>,
        outs: Box<[Reg]>,
    },
    /// An enum value's name, or the value a name names and whether one does.
    Enum {
        op: EnumOp,
        desc: Arc<EnumDesc>,
        src: Operand,
        outs: Box<[Reg]>,
    },
    /// Reads instance variable `slot` (the asset's variable order).
    LoadVar {
        dst: Reg,
        slot: u16,
    },
    StoreVar {
        slot: u16,
        src: Operand,
    },
    Jump {
        target: Label,
    },
    JumpIf {
        cond: Operand,
        target: Label,
    },
    JumpIfNot {
        cond: Operand,
        target: Label,
    },
    /// Jumps to the first case equal to `value`, or to `default`.
    Switch {
        value: Operand,
        cases: Box<[(ConstId, Label)]>,
        default: Label,
    },
    /// Runs the chain at `target` and continues here when it returns.
    CallLocal {
        target: Label,
    },
    /// Ends a chain: back to the last [`Instr::CallLocal`], or the end of the event or call.
    Ret,
    /// Counts an iteration in `counter` and fails the event once it passes `max`.
    LoopGuard {
        counter: Reg,
        max: u32,
    },
    /// Calls function `function` (an index into [`CompiledGraph::functions`]) of this graph;
    /// its outputs go to `outs`.
    Call {
        function: u16,
        args: Box<[Operand]>,
        outs: Box<[Reg]>,
    },
    /// Runs custom event `event` of this graph now, with arguments.
    CallEvent {
        event: u16,
        args: Box<[Operand]>,
    },
    /// Calls an engine function. With one output the result goes there; with more, the
    /// result is a struct whose fields go to the outputs in order.
    CallNative {
        name: NameId,
        args: Box<[Operand]>,
        outs: Box<[Reg]>,
    },
    /// Calls a component function on `target` (0 for the graph's own entity).
    CallComponent {
        component: NameId,
        function: NameId,
        target: Operand,
        args: Box<[Operand]>,
        outs: Box<[Reg]>,
    },
    CallLibrary {
        library: NameId,
        function: NameId,
        args: Box<[Operand]>,
        outs: Box<[Reg]>,
    },
    GetField {
        component: NameId,
        field: NameId,
        target: Operand,
        dst: Reg,
    },
    SetField {
        component: NameId,
        field: NameId,
        target: Operand,
        src: Operand,
    },
    /// Asks the host a networking question about `target` (ignored by `IsServer`).
    Net {
        query: NetQuery,
        target: Operand,
        dst: Reg,
    },
    /// Sends an RPC through the host. When the host says it runs here, `local` (the graph's
    /// own function or custom event) runs now; other components' RPCs the host runs itself.
    CallRpc {
        component: Option<NameId>,
        function: NameId,
        target: Operand,
        args: Box<[Operand]>,
        local: Option<LocalCall>,
    },
    /// Returns from a function with its outputs.
    Return {
        values: Box<[Operand]>,
    },
    /// Suspends the event for `seconds`.
    WaitSeconds {
        seconds: Operand,
    },
    /// Suspends the event until the next tick.
    WaitTick,
    /// A timer of the graph's, in the table in variable `slot`: `event` is the custom event
    /// `Set` runs; `args` are the node's inputs; `dst` its output.
    Timer {
        op: TimerOp,
        slot: u16,
        event: u16,
        args: Box<[Operand]>,
        dst: Option<Reg>,
    },
    /// Raises the graph's declared event `event` with `args` ([`crate::vm::Host::emit_event`]).
    Emit {
        event: NameId,
        args: Box<[Operand]>,
    },
    /// Binds or unbinds the graph's custom event `handler` to `event` of `component` on the
    /// entity `source` (0 for this one) ([`crate::vm::Host::bind_event`]).
    Bind {
        bind: bool,
        source: Operand,
        component: NameId,
        event: NameId,
        handler: NameId,
    },
    /// Waits for the next fixed tick ([`crate::vm::fixed_tick`]).
    WaitFixedTick,
    /// [`Instr::WaitSeconds`], except that a run reaching it while another waits there starts
    /// that wait over rather than ending.
    WaitSecondsRetrigger {
        seconds: Operand,
    },
    /// A MultiGate's choice: the output to run next (or -1 for none), updating the node's
    /// state (the outputs run, the next in order, its random stream).
    MultiGate {
        count: u8,
        fired: Reg,
        next: Reg,
        stream: Reg,
        random: Operand,
        looped: Operand,
        start: Operand,
        dst: Reg,
    },
    /// The seconds between the last suspension and resuming.
    WaitElapsed {
        dst: Reg,
    },
    // Superinstructions (Phase 38e). [`crate::vm::Program::new`] puts one in place of the
    // first of two instructions where the second is reached only from the first (see
    // [`landings`]); the second stays where it was. The fused one does both and skips the
    // second, or does just the first when the debugger is on, the budget has one instruction
    // left or the operands aren't two numbers or bools, so a debugged run steps through the
    // code as compiled.
    /// [`Instr::LoadVar`] then a two-operand [`Instr::Math`].
    LoadVarMath {
        slot: u16,
        dst: Reg,
        func: MathFn,
        a: Operand,
        b: Operand,
        out: Reg,
    },
    /// A two-operand [`Instr::Math`] (`math`, as it was) then [`Instr::StoreVar`] of its result.
    MathStoreVar {
        math: Box<Instr>,
        func: MathFn,
        a: Operand,
        b: Operand,
        out: Reg,
        slot: u16,
    },
    /// A two-operand [`Instr::Math`] (`math`, as it was) then a jump to `target` when its
    /// result is `when` ([`Instr::JumpIf`] or [`Instr::JumpIfNot`]).
    MathJump {
        math: Box<Instr>,
        func: MathFn,
        a: Operand,
        b: Operand,
        out: Reg,
        when: bool,
        target: Label,
    },
}

/// Where a run can arrive other than from the instruction before: jump and call targets,
/// event entries, the debugger's stops, and the instruction after anything that can leave
/// the frame (a call, a wait) or jump. Only the instructions that just compute fall through
/// to a place that isn't one.
pub fn landings(graph: &CompiledGraph, body: &Body) -> std::collections::BTreeSet<u32> {
    let mut at = std::collections::BTreeSet::new();
    let index = graph.bodies.iter().position(|b| std::ptr::eq(b, body));
    for entry in &graph.events {
        if Some(entry.body as usize) == index {
            at.insert(entry.entry.0);
        }
    }
    for (label, _) in &body.stops {
        at.insert(label.0);
    }
    for (i, instr) in body.code.iter().enumerate() {
        let after = i as u32 + 1;
        match instr {
            Instr::Jump { target }
            | Instr::JumpIf { target, .. }
            | Instr::JumpIfNot { target, .. }
            | Instr::CallLocal { target }
            | Instr::MathJump { target, .. } => {
                at.insert(target.0);
            }
            Instr::Switch { cases, default, .. } => {
                at.insert(default.0);
                at.extend(cases.iter().map(|(_, label)| label.0));
            }
            _ => {}
        }
        let computes = matches!(
            instr,
            Instr::Copy { .. }
                | Instr::Math { .. }
                | Instr::Convert { .. }
                | Instr::Select { .. }
                | Instr::ArrayLen { .. }
                | Instr::MakeArray { .. }
                | Instr::ArrayGet { .. }
                | Instr::Struct { .. }
                | Instr::Enum { .. }
                | Instr::LoadVar { .. }
                | Instr::StoreVar { .. }
        );
        if !computes {
            at.insert(after);
        }
    }
    at
}

/// Puts superinstructions in place of the pairs they fuse (see [`Instr::LoadVarMath`]).
pub fn fuse(graph: &mut CompiledGraph) {
    for b in 0..graph.bodies.len() {
        let landings = landings(graph, &graph.bodies[b]);
        let code = &mut graph.bodies[b].code;
        for i in 0..code.len().saturating_sub(1) {
            if landings.contains(&(i as u32 + 1)) {
                continue;
            }
            let fused = match (&code[i], &code[i + 1]) {
                (
                    Instr::LoadVar { dst, slot },
                    Instr::Math {
                        func, args, outs, ..
                    },
                ) if args.len() == 2 && outs.len() == 1 => Some(Instr::LoadVarMath {
                    slot: *slot,
                    dst: *dst,
                    func: *func,
                    a: args[0],
                    b: args[1],
                    out: outs[0],
                }),
                (
                    math @ Instr::Math {
                        func, args, outs, ..
                    },
                    second,
                ) if args.len() == 2 && outs.len() == 1 => match second {
                    Instr::StoreVar {
                        slot,
                        src: Operand::Reg(src),
                    } if *src == outs[0] => Some(Instr::MathStoreVar {
                        math: Box::new(math.clone()),
                        func: *func,
                        a: args[0],
                        b: args[1],
                        out: outs[0],
                        slot: *slot,
                    }),
                    Instr::JumpIf {
                        cond: Operand::Reg(cond),
                        target,
                    }
                    | Instr::JumpIfNot {
                        cond: Operand::Reg(cond),
                        target,
                    } if *cond == outs[0] => Some(Instr::MathJump {
                        math: Box::new(math.clone()),
                        func: *func,
                        a: args[0],
                        b: args[1],
                        out: outs[0],
                        when: matches!(second, Instr::JumpIf { .. }),
                        target: *target,
                    }),
                    _ => None,
                },
                _ => None,
            };
            if let Some(fused) = fused {
                code[i] = fused;
            }
        }
    }
}

/// The graph's own function or custom event an RPC runs here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalCall {
    /// An index into [`CompiledGraph::functions`].
    Function(u16),
    /// An index into [`CompiledGraph::events`].
    Event(u16),
}

/// What a body is.
#[derive(Debug, Clone, PartialEq)]
pub enum BodyKind {
    /// Registers persist in the instance; events enter at their entry points.
    EventGraph,
    /// A call: arguments arrive in `params`, and a chain ending without a Return returns
    /// the outputs' zero values.
    Function {
        params: Vec<Reg>,
        outputs: Vec<SlotType>,
        pure: bool,
    },
}

/// Where an instruction came from, for errors and the debugger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    /// The node in this body: for a node expanded from a macro, the macro instance.
    pub node: NodeId,
    /// For a node expanded from a macro: its id inside the macro that defines it.
    pub inner: Option<NodeId>,
}

/// An event graph or function compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub section: Section,
    pub kind: BodyKind,
    /// The type of every register (they start at the type's zero value).
    pub registers: Vec<SlotType>,
    pub code: Vec<Instr>,
    /// One per instruction.
    pub origins: Vec<Origin>,
    /// Where the debugger can stop: the start of each impure node's code (before its pure
    /// inputs are evaluated), in instruction order.
    pub stops: Vec<(Label, Origin)>,
    /// The registers holding nodes' value outputs, for the debugger to read.
    pub pins: Vec<PinSlot>,
    /// Registers that start at a value rather than their type's zero: the outputs of pure
    /// nodes whose inputs are all constants, computed when the graph was compiled.
    pub initial: Vec<(Reg, ConstId)>,
    /// Pure nodes' outputs holding strings, arrays or structs: an event graph's are cleared
    /// when an event ends with no other waiting, so an old value isn't kept alive. Pure nodes
    /// run again before anything reads them, so nothing a graph does can tell.
    pub scratch: Vec<Reg>,
}

/// A value output pin of a node (not one inside a macro) and the register holding it.
#[derive(Debug, Clone, PartialEq)]
pub struct PinSlot {
    pub node: NodeId,
    pub pin: String,
    pub reg: Reg,
}

/// An event entry point into an event graph body.
#[derive(Debug, Clone, PartialEq)]
pub struct EventEntry {
    pub op: EventOp,
    /// Index into [`CompiledGraph::bodies`].
    pub body: u16,
    pub entry: Label,
    /// Where the event's arguments go.
    pub params: Vec<Reg>,
    pub node: NodeId,
}

/// A graph variable of the instance.
#[derive(Debug, Clone, PartialEq)]
pub struct VariableSlot {
    pub name: String,
    pub ty: TypeDesc,
    pub default: PropertyValue,
    /// For a replicated variable: the function clients run when a new value arrives.
    pub notify: Option<String>,
}

/// A pose node and the id it passes to the host, so the host can key that node's state (a
/// clip player's playback time) and the debugger can name the node again.
///
/// The id is a hash of where the node sits, not a counter: the section it is in, the id of
/// the node the author sees, and, for a node a macro brought in, the id inside the macro. So
/// it is the same on every tick, the same across a recompile, and unchanged by edits
/// elsewhere in the asset; two nodes whose hashes collide are pushed apart at compile time,
/// which is why this table, rather than the hash alone, is the truth.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimNode {
    pub id: u32,
    pub section: Section,
    pub origin: Origin,
    /// The host function the node calls.
    pub native: String,
}

/// A graph asset compiled.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CompiledGraph {
    pub variables: Vec<VariableSlot>,
    /// Event graphs first, in asset order, then functions in asset order.
    pub bodies: Vec<Body>,
    /// Function name to body index.
    pub functions: Vec<(String, u16)>,
    pub events: Vec<EventEntry>,
    pub constants: Vec<PropertyValue>,
    pub names: Vec<String>,
    /// Animation graphs: the state machines the `State Machine` nodes drive, as written.
    pub state_machines: Vec<StateMachine>,
    /// Animation graphs: every pose node, by the id it gives the host.
    pub anim_nodes: Vec<AnimNode>,
}

impl CompiledGraph {
    pub fn function(&self, name: &str) -> Option<&Body> {
        self.functions
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| &self.bodies[*b as usize])
    }

    pub fn body(&self, section: &Section) -> Option<&Body> {
        self.bodies.iter().find(|b| &b.section == section)
    }

    /// The instructions of a body as text, one per line: `12  JumpIfNot r3 -> 20   ; node 4`.
    pub fn disassemble(&self, body: &Body) -> String {
        let mut out = String::new();
        for (i, instr) in body.code.iter().enumerate() {
            let origin = body.origins[i];
            let via = origin
                .inner
                .map(|v| format!(" ({v} inside)"))
                .unwrap_or_default();
            let text = Disasm { graph: self, instr }.to_string();
            out.push_str(&format!("{i:>3}  {text:<48} ; node {}{via}\n", origin.node));
        }
        out
    }
}

struct Disasm<'a> {
    graph: &'a CompiledGraph,
    instr: &'a Instr,
}

impl Disasm<'_> {
    fn operand(&self, op: &Operand) -> String {
        match op {
            Operand::Reg(r) => format!("r{}", r.0),
            Operand::Const(c) => format!("{}", self.graph.constants[c.0 as usize]),
        }
    }

    fn operands(&self, ops: &[Operand]) -> String {
        ops.iter()
            .map(|o| self.operand(o))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn regs(regs: &[Reg]) -> String {
        regs.iter()
            .map(|r| format!("r{}", r.0))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn name(&self, id: NameId) -> &str {
        &self.graph.names[id.0 as usize]
    }
}

impl fmt::Display for Disasm<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = |r: &Reg| format!("r{}", r.0);
        match self.instr {
            Instr::Copy { dst, src } => write!(f, "Copy {} <- {}", r(dst), self.operand(src)),
            Instr::Math {
                func,
                kind,
                args,
                outs,
            } => write!(
                f,
                "{func:?}.{kind} {} <- {}",
                Self::regs(outs),
                self.operands(args)
            ),
            Instr::Convert { from, to, dst, src } => {
                write!(
                    f,
                    "Convert {from}->{to} {} <- {}",
                    r(dst),
                    self.operand(src)
                )
            }
            Instr::Select {
                dst,
                index,
                options,
            } => write!(
                f,
                "Select {} <- [{}] at {}",
                r(dst),
                self.operands(options),
                self.operand(index)
            ),
            Instr::ArrayLen { dst, array } => {
                write!(f, "ArrayLen {} <- {}", r(dst), self.operand(array))
            }
            Instr::MakeArray { dst, items } => {
                write!(f, "MakeArray {} <- [{}]", r(dst), self.operands(items))
            }
            Instr::Struct {
                op,
                fields,
                args,
                outs,
            } => write!(
                f,
                "Struct{op:?} {} <- {} [{}]",
                Self::regs(outs),
                self.operands(args),
                fields.join(", ")
            ),
            Instr::Enum {
                op,
                desc,
                src,
                outs,
            } => write!(
                f,
                "Enum{op:?}.{} {} <- {}",
                desc.name,
                Self::regs(outs),
                self.operand(src)
            ),
            Instr::ArrayGet { dst, array, index } => write!(
                f,
                "ArrayGet {} <- {}[{}]",
                r(dst),
                self.operand(array),
                self.operand(index)
            ),
            Instr::LoadVar { dst, slot } => write!(
                f,
                "LoadVar {} <- {}",
                r(dst),
                self.graph.variables[*slot as usize].name
            ),
            Instr::StoreVar { slot, src } => write!(
                f,
                "StoreVar {} <- {}",
                self.graph.variables[*slot as usize].name,
                self.operand(src)
            ),
            Instr::Jump { target } => write!(f, "Jump -> {}", target.0),
            Instr::JumpIf { cond, target } => {
                write!(f, "JumpIf {} -> {}", self.operand(cond), target.0)
            }
            Instr::JumpIfNot { cond, target } => {
                write!(f, "JumpIfNot {} -> {}", self.operand(cond), target.0)
            }
            Instr::Switch {
                value,
                cases,
                default,
            } => {
                let cases = cases
                    .iter()
                    .map(|(c, l)| format!("{} -> {}", self.graph.constants[c.0 as usize], l.0))
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(
                    f,
                    "Switch {} [{cases}] else -> {}",
                    self.operand(value),
                    default.0
                )
            }
            Instr::CallLocal { target } => write!(f, "CallLocal -> {}", target.0),
            Instr::Ret => f.write_str("Ret"),
            Instr::LoopGuard { counter, max } => write!(f, "LoopGuard {} max {max}", r(counter)),
            Instr::Call {
                function,
                args,
                outs,
            } => write!(
                f,
                "Call {} ({}) -> ({})",
                self.graph.functions[*function as usize].0,
                self.operands(args),
                Self::regs(outs)
            ),
            Instr::CallEvent { event, args } => {
                let name = match &self.graph.events[*event as usize].op {
                    EventOp::Custom(name) => name.as_str(),
                    _ => "?",
                };
                write!(f, "CallEvent {name} ({})", self.operands(args))
            }
            Instr::CallNative { name, args, outs } => write!(
                f,
                "CallNative {} ({}) -> ({})",
                self.name(*name),
                self.operands(args),
                outs.iter().map(r).collect::<Vec<_>>().join(", ")
            ),
            Instr::CallComponent {
                component,
                function,
                target,
                args,
                outs,
            } => write!(
                f,
                "CallComponent {}.{} on {} ({}) -> ({})",
                self.name(*component),
                self.name(*function),
                self.operand(target),
                self.operands(args),
                Self::regs(outs)
            ),
            Instr::CallLibrary {
                library,
                function,
                args,
                outs,
            } => write!(
                f,
                "CallLibrary {}.{} ({}) -> ({})",
                self.name(*library),
                self.name(*function),
                self.operands(args),
                Self::regs(outs)
            ),
            Instr::GetField {
                component,
                field,
                target,
                dst,
            } => write!(
                f,
                "GetField {} <- {}.{} of {}",
                r(dst),
                self.name(*component),
                self.name(*field),
                self.operand(target)
            ),
            Instr::SetField {
                component,
                field,
                target,
                src,
            } => write!(
                f,
                "SetField {}.{} of {} <- {}",
                self.name(*component),
                self.name(*field),
                self.operand(target),
                self.operand(src)
            ),
            Instr::Net { query, target, dst } => {
                write!(f, "Net {query:?} {} of {}", r(dst), self.operand(target))
            }
            Instr::CallRpc {
                component,
                function,
                target,
                args,
                local,
            } => {
                let component = component.map_or("self", |c| self.name(c));
                let local = match local {
                    Some(LocalCall::Function(i)) => {
                        format!(" else Call {}", self.graph.functions[*i as usize].0)
                    }
                    Some(LocalCall::Event(_)) => " else CallEvent".to_owned(),
                    None => String::new(),
                };
                write!(
                    f,
                    "CallRpc {component}.{} on {} ({}){local}",
                    self.name(*function),
                    self.operand(target),
                    self.operands(args)
                )
            }
            Instr::Return { values } => write!(f, "Return ({})", self.operands(values)),
            Instr::WaitSeconds { seconds } => write!(f, "WaitSeconds {}", self.operand(seconds)),
            Instr::WaitTick => f.write_str("WaitTick"),
            Instr::WaitFixedTick => f.write_str("WaitFixedTick"),
            Instr::Emit { event, args } => {
                write!(f, "Emit {} [{}]", self.name(*event), self.operands(args))
            }
            Instr::Bind {
                bind,
                source,
                component,
                event,
                handler,
            } => write!(
                f,
                "{} {}.{} on {} -> {}",
                if *bind { "Bind" } else { "Unbind" },
                self.name(*component),
                self.name(*event),
                self.operand(source),
                self.name(*handler)
            ),
            Instr::Timer {
                op,
                slot,
                event,
                args,
                dst,
            } => write!(
                f,
                "Timer{op:?} {} <- table v{slot} event {event} [{}]",
                dst.map_or_else(|| "-".to_owned(), |d| r(&d).to_string()),
                self.operands(args)
            ),
            Instr::WaitSecondsRetrigger { seconds } => {
                write!(f, "WaitSecondsRetrigger {}", self.operand(seconds))
            }
            Instr::MultiGate {
                count,
                fired,
                next,
                stream,
                random,
                looped,
                start,
                dst,
            } => write!(
                f,
                "MultiGate {} <- of {count} fired {} next {} stream {} random {} loop {} start {}",
                r(dst),
                r(fired),
                r(next),
                r(stream),
                self.operand(random),
                self.operand(looped),
                self.operand(start)
            ),
            Instr::WaitElapsed { dst } => write!(f, "WaitElapsed {}", r(dst)),
            Instr::LoadVarMath {
                slot,
                dst,
                func,
                a,
                b,
                out,
            } => write!(
                f,
                "LoadVarMath {} <- var{slot}; {func:?} {} <- {}, {}",
                r(dst),
                r(out),
                self.operand(a),
                self.operand(b)
            ),
            Instr::MathStoreVar {
                func,
                a,
                b,
                out,
                slot,
                ..
            } => write!(
                f,
                "MathStoreVar {func:?} {} <- {}, {}; var{slot} <- {}",
                r(out),
                self.operand(a),
                self.operand(b),
                r(out)
            ),
            Instr::MathJump {
                func,
                a,
                b,
                out,
                when,
                target,
                ..
            } => write!(
                f,
                "MathJump {func:?} {} <- {}, {}; if {when} -> {}",
                r(out),
                self.operand(a),
                self.operand(b),
                target.0
            ),
        }
    }
}
