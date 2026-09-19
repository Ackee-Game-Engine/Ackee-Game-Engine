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

use ackee_reflect::{PropertyType, PropertyValue, TypeDesc};

use crate::asset::NodeId;
use crate::diagnostic::Section;
use crate::registry::{EventOp, MathFn, NetQuery};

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
    ArrayGet {
        dst: Reg,
        array: Operand,
        index: Operand,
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
    CallNative {
        name: NameId,
        /// The function's index in the host's native table, resolved when the graph was
        /// compiled; the host checks it against the name, so a program compiled against
        /// another table still runs, just slower.
        native: u32,
        args: Box<[Operand]>,
        out: Option<Reg>,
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
    /// The seconds between the last suspension and resuming.
    WaitElapsed {
        dst: Reg,
    },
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
        outputs: Vec<TypeDesc>,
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
    pub registers: Vec<TypeDesc>,
    pub code: Vec<Instr>,
    /// One per instruction.
    pub origins: Vec<Origin>,
    /// Where the debugger can stop: the start of each impure node's code (before its pure
    /// inputs are evaluated), in instruction order.
    pub stops: Vec<(Label, Origin)>,
    /// The registers holding nodes' value outputs, for the debugger to read.
    pub pins: Vec<PinSlot>,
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
            Instr::CallNative {
                name, args, out, ..
            } => write!(
                f,
                "CallNative {} ({}) -> ({})",
                self.name(*name),
                self.operands(args),
                out.map(|o| r(&o)).unwrap_or_default()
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
            Instr::WaitElapsed { dst } => write!(f, "WaitElapsed {}", r(dst)),
        }
    }
}
