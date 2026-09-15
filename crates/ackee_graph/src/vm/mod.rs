//! The graph VM: a register interpreter for [`CompiledGraph`]s.
//!
//! A [`Program`] is a compiled graph ready to run; an [`Instance`] is one component's state:
//! its variables, the registers of its event graphs (which persist between events), and the
//! events suspended by latent nodes. The engine reaches in through a [`Host`]: engine
//! functions, component functions and fields, and function libraries.
//!
//! - [`fire`] runs an event to completion or to its first wait.
//! - [`call`] runs a function of the graph (functions never wait).
//! - [`tick`] advances the instance's clock and resumes the events whose wait is over.
//! - [`notify_replicated`] runs a replicated variable's notify function and RepNotify events.
//!
//! Each of those gets [`INSTRUCTION_BUDGET`] instructions; running out, a While loop passing
//! its cap, calls nesting past [`MAX_CALL_DEPTH`], division by zero, an array index out of
//! range and host failures stop the event with a [`RuntimeError`] naming the node. The
//! instance stays usable: the event's work so far is kept, and later events run normally.

mod math;
mod value;

use std::fmt;

use ackee_reflect::PropertyValue;

pub use value::Value;

use crate::compile::{Body, BodyKind, CompiledGraph, Instr, LocalCall, Operand, Origin, Reg};
use crate::diagnostic::{Location, Section};
use crate::registry::{EventOp, MathFn, NetQuery};

/// Instructions an event (or a resumption, or a call from the host) may run.
pub const INSTRUCTION_BUDGET: u32 = 1_000_000;

/// How deeply graph functions, custom events and local chains may nest.
pub const MAX_CALL_DEPTH: usize = 256;

/// What a graph can ask of the engine. Entity arguments are entity bits, with 0 meaning the
/// graph's own entity.
pub trait Host {
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String>;

    fn call_component(
        &mut self,
        target: u64,
        component: &str,
        function: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, String>;

    fn call_library(
        &mut self,
        library: &str,
        function: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, String>;

    fn get_field(&mut self, target: u64, component: &str, field: &str) -> Result<Value, String>;

    fn set_field(
        &mut self,
        target: u64,
        component: &str,
        field: &str,
        value: &Value,
    ) -> Result<(), String>;

    /// Whether this machine decides `target`'s state. Standalone play has authority.
    fn has_authority(&mut self, _target: u64) -> bool {
        true
    }

    /// Whether this machine's player controls `target`. Standalone play controls
    /// everything.
    fn is_locally_controlled(&mut self, _target: u64) -> bool {
        true
    }

    /// Whether this machine is a dedicated or listen server.
    fn is_server(&mut self) -> bool {
        false
    }

    /// Sends an RPC: `component` is `None` for the graph's own function or custom event.
    /// Returns whether it also runs here, now; for the graph's own RPCs the VM then runs it
    /// (the host runs other components' itself). Standalone play runs every RPC here.
    fn call_rpc(
        &mut self,
        _target: u64,
        _component: Option<&str>,
        _function: &str,
        _args: &[Value],
    ) -> Result<bool, String> {
        Ok(true)
    }
}

/// A host that offers nothing: every request fails.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoHost;

impl Host for NoHost {
    fn call_native(&mut self, name: &str, _: &[Value]) -> Result<Option<Value>, String> {
        Err(format!("no engine function `{name}`"))
    }

    fn call_component(
        &mut self,
        _: u64,
        c: &str,
        f: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err(format!("no component function `{c}.{f}`"))
    }

    fn call_library(&mut self, l: &str, f: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err(format!("no library function `{l}.{f}`"))
    }

    fn get_field(&mut self, _: u64, c: &str, f: &str) -> Result<Value, String> {
        Err(format!("no field `{c}.{f}`"))
    }

    fn set_field(&mut self, _: u64, c: &str, f: &str, _: &Value) -> Result<(), String> {
        Err(format!("no field `{c}.{f}`"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeErrorKind {
    /// The event ran more than [`INSTRUCTION_BUDGET`] instructions.
    Budget,
    /// A While loop passed its `max_iterations`.
    LoopLimit(u32),
    /// Calls nested more than [`MAX_CALL_DEPTH`] deep.
    CallDepth,
    IndexOutOfRange {
        index: i32,
        len: usize,
    },
    /// A math operation failed (division by zero).
    Math(String),
    /// The host refused a request.
    Host(String),
    /// Something the compiler should have prevented (a bug, or a program built by hand).
    Invalid(String),
}

/// An error that stopped an event or call, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeError {
    pub kind: RuntimeErrorKind,
    pub section: Section,
    pub origin: Origin,
    pub pc: u32,
}

impl RuntimeError {
    pub fn location(&self) -> Location {
        Location::section(self.section.clone()).node(self.origin.node)
    }
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.location())?;
        match &self.kind {
            RuntimeErrorKind::Budget => {
                write!(f, "ran {INSTRUCTION_BUDGET} instructions without finishing")
            }
            RuntimeErrorKind::LoopLimit(max) => write!(f, "a While loop ran {max} times"),
            RuntimeErrorKind::CallDepth => {
                write!(f, "calls nested more than {MAX_CALL_DEPTH} deep")
            }
            RuntimeErrorKind::IndexOutOfRange { index, len } => {
                write!(f, "index {index} is outside an array of {len}")
            }
            RuntimeErrorKind::Math(message)
            | RuntimeErrorKind::Host(message)
            | RuntimeErrorKind::Invalid(message) => f.write_str(message),
        }?;
        if let Some(inner) = self.origin.inner {
            write!(f, " (node {inner} inside the macro)")?;
        }
        Ok(())
    }
}

impl std::error::Error for RuntimeError {}

/// A compiled graph ready to run: constants converted to VM values and the starting value of
/// every register.
#[derive(Debug, Clone)]
pub struct Program {
    graph: CompiledGraph,
    constants: Vec<Value>,
    registers: Vec<Vec<Value>>,
}

impl Program {
    pub fn new(graph: CompiledGraph) -> Self {
        let constants = graph.constants.iter().map(Value::from).collect();
        let registers = graph
            .bodies
            .iter()
            .map(|b| b.registers.iter().map(Value::default_for).collect())
            .collect();
        Self {
            graph,
            constants,
            registers,
        }
    }

    pub fn graph(&self) -> &CompiledGraph {
        &self.graph
    }

    /// The index of the first event entry with this op.
    pub fn event(&self, op: &EventOp) -> Option<usize> {
        self.graph.events.iter().position(|e| &e.op == op)
    }

    /// A new instance: variables at their defaults, registers at their types' zero values.
    pub fn instantiate(&self) -> Instance {
        Instance {
            variables: self
                .graph
                .variables
                .iter()
                .map(|v| Value::from(&v.default))
                .collect(),
            ubergraphs: self
                .graph
                .bodies
                .iter()
                .zip(&self.registers)
                .map(|(b, r)| match b.kind {
                    BodyKind::EventGraph => r.clone(),
                    BodyKind::Function { .. } => Vec::new(),
                })
                .collect(),
            suspended: Vec::new(),
            time: 0.0,
            ticks: 0,
        }
    }
}

/// When a suspended event resumes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Resume {
    /// Once the instance's clock reaches this time.
    At(f64),
    /// On the next tick after the one it suspended in.
    NextTick(u64),
}

#[derive(Debug, Clone, Default)]
struct Frame {
    body: u16,
    pc: u32,
    /// Return addresses of local chain calls.
    stack: Vec<u32>,
    /// A function's registers (event graphs use the instance's).
    locals: Vec<Value>,
    /// Seconds between the last suspension and resuming.
    elapsed: f32,
}

#[derive(Debug, Clone)]
struct Suspended {
    frame: Frame,
    resume: Resume,
    since: f64,
}

/// One component's graph state.
#[derive(Debug, Clone)]
pub struct Instance {
    /// Variables in the graph's variable order.
    pub variables: Vec<Value>,
    ubergraphs: Vec<Vec<Value>>,
    suspended: Vec<Suspended>,
    time: f64,
    ticks: u64,
}

impl Instance {
    /// A variable by name.
    pub fn variable(&self, program: &Program, name: &str) -> Option<&Value> {
        let slot = program
            .graph
            .variables
            .iter()
            .position(|v| v.name == name)?;
        self.variables.get(slot)
    }

    /// Sets a variable by name from a reflected value of its type.
    pub fn set_variable(
        &mut self,
        program: &Program,
        name: &str,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let slot = program
            .graph
            .variables
            .iter()
            .position(|v| v.name == name)
            .ok_or_else(|| format!("no variable `{name}`"))?;
        let ty = &program.graph.variables[slot].ty;
        if !value.matches(ty) {
            return Err(format!("`{name}` is a {ty}, not a {}", value.kind()));
        }
        self.variables[slot] = Value::from(value);
        Ok(())
    }

    /// Events waiting to resume.
    pub fn suspended(&self) -> usize {
        self.suspended.len()
    }

    /// Seconds ticked so far.
    pub fn time(&self) -> f64 {
        self.time
    }
}

/// Errors travel boxed inside the interpreter, so results stay two words wide.
type Fault = Box<RuntimeError>;

enum Outcome {
    /// Finished, with a function's outputs.
    Done(Vec<Value>),
    Suspended,
}

struct Exec<'a> {
    program: &'a Program,
    host: &'a mut dyn Host,
    budget: u32,
    depth: usize,
}

/// Runs event `event` (an index into the graph's events) with its arguments.
pub fn fire(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    event: usize,
    args: &[Value],
) -> Result<(), RuntimeError> {
    let mut exec = Exec {
        program,
        host,
        budget: INSTRUCTION_BUDGET,
        depth: 0,
    };
    exec.fire(instance, event, args).map_err(|e| *e)
}

/// Calls a function of the graph and returns its outputs.
pub fn call(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    function: &str,
    args: &[Value],
) -> Result<Vec<Value>, RuntimeError> {
    let index = program
        .graph
        .functions
        .iter()
        .position(|(n, _)| n == function)
        .ok_or_else(|| RuntimeError {
            kind: RuntimeErrorKind::Invalid(format!("no function `{function}`")),
            section: Section::Function(function.to_owned()),
            origin: Origin {
                node: crate::asset::NodeId(0),
                inner: None,
            },
            pc: 0,
        })?;
    let mut exec = Exec {
        program,
        host,
        budget: INSTRUCTION_BUDGET,
        depth: 0,
    };
    exec.call_function(instance, index, args).map_err(|e| *e)
}

/// A client received a new value of replicated variable `variable`: runs its notify function,
/// then its RepNotify events, in the order the graph declares them. Does nothing for a
/// variable without either.
pub fn notify_replicated(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    variable: &str,
) -> Result<(), RuntimeError> {
    let mut exec = Exec {
        program,
        host,
        budget: INSTRUCTION_BUDGET,
        depth: 0,
    };
    let notify = program
        .graph
        .variables
        .iter()
        .find(|v| v.name == variable)
        .and_then(|v| v.notify.as_deref());
    if let Some(function) = notify
        && let Some(index) = program
            .graph
            .functions
            .iter()
            .position(|(n, _)| n == function)
    {
        exec.call_function(instance, index, &[]).map_err(|e| *e)?;
    }
    for (index, event) in program.graph.events.iter().enumerate() {
        if matches!(&event.op, EventOp::RepNotify(name) if name == variable) {
            exec.fire(instance, index, &[]).map_err(|e| *e)?;
        }
    }
    Ok(())
}

/// Advances the instance's clock by `delta_seconds` and resumes every suspended event whose
/// wait is over, in the order they suspended. Each resumption gets its own budget; the errors
/// of those that fail are returned (their events end).
pub fn tick(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    delta_seconds: f32,
) -> Vec<RuntimeError> {
    instance.ticks += 1;
    instance.time += f64::from(delta_seconds.max(0.0));
    let waiting = std::mem::take(&mut instance.suspended);
    let mut still = Vec::new();
    let mut errors = Vec::new();
    for mut suspended in waiting {
        let ready = match suspended.resume {
            Resume::At(time) => instance.time >= time,
            Resume::NextTick(tick) => instance.ticks > tick,
        };
        if !ready {
            still.push(suspended);
            continue;
        }
        suspended.frame.elapsed = (instance.time - suspended.since) as f32;
        let mut exec = Exec {
            program,
            host: &mut *host,
            budget: INSTRUCTION_BUDGET,
            depth: 0,
        };
        if let Err(error) = exec.run(instance, &mut suspended.frame) {
            errors.push(*error);
        }
    }
    // Frames that suspended while resuming are already in the list; the older ones go first.
    still.append(&mut instance.suspended);
    instance.suspended = still;
    errors
}

impl Exec<'_> {
    fn body(&self, index: u16) -> &Body {
        &self.program.graph.bodies[index as usize]
    }

    fn error(&self, frame: &Frame, kind: RuntimeErrorKind) -> Fault {
        let body = self.body(frame.body);
        let pc = frame.pc.min(body.code.len().saturating_sub(1) as u32);
        Box::new(RuntimeError {
            kind,
            section: body.section.clone(),
            origin: body.origins.get(pc as usize).copied().unwrap_or(Origin {
                node: crate::asset::NodeId(0),
                inner: None,
            }),
            pc: frame.pc,
        })
    }

    fn fire(&mut self, instance: &mut Instance, event: usize, args: &[Value]) -> Result<(), Fault> {
        let Some(entry) = self.program.graph.events.get(event) else {
            return Err(Box::new(RuntimeError {
                kind: RuntimeErrorKind::Invalid(format!("no event {event}")),
                section: Section::Asset,
                origin: Origin {
                    node: crate::asset::NodeId(0),
                    inner: None,
                },
                pc: 0,
            }));
        };
        let mut frame = Frame {
            body: entry.body,
            pc: entry.entry.0,
            ..Frame::default()
        };
        if args.len() != entry.params.len() {
            return Err(self.error(
                &frame,
                RuntimeErrorKind::Invalid(format!(
                    "the event takes {} argument(s), got {}",
                    entry.params.len(),
                    args.len()
                )),
            ));
        }
        let registers = &mut instance.ubergraphs[entry.body as usize];
        for (reg, arg) in entry.params.iter().zip(args) {
            registers[reg.0 as usize] = arg.clone();
        }
        self.run(instance, &mut frame).map(|_| ())
    }

    fn call_function(
        &mut self,
        instance: &mut Instance,
        index: usize,
        args: &[Value],
    ) -> Result<Vec<Value>, Fault> {
        let body_index = self.program.graph.functions[index].1;
        let body = self.body(body_index);
        let BodyKind::Function { params, .. } = &body.kind else {
            unreachable!("functions have function bodies");
        };
        let mut frame = Frame {
            body: body_index,
            locals: self.program.registers[body_index as usize].clone(),
            ..Frame::default()
        };
        if args.len() != params.len() {
            return Err(self.error(
                &frame,
                RuntimeErrorKind::Invalid(format!(
                    "the function takes {} argument(s), got {}",
                    params.len(),
                    args.len()
                )),
            ));
        }
        for (reg, arg) in params.iter().zip(args) {
            frame.locals[reg.0 as usize] = arg.clone();
        }
        match self.run(instance, &mut frame)? {
            Outcome::Done(outputs) => Ok(outputs),
            Outcome::Suspended => Err(self.error(
                &frame,
                RuntimeErrorKind::Invalid("a function can't wait".into()),
            )),
        }
    }

    #[inline]
    fn get(&self, frame: &Frame, op: Operand) -> Value {
        match op {
            Operand::Const(c) => self.program.constants[c.0 as usize].clone(),
            Operand::Reg(r) => frame.locals[r.0 as usize].clone(),
        }
    }

    #[inline]
    fn set(frame: &mut Frame, r: Reg, value: Value) {
        frame.locals[r.0 as usize] = value;
    }

    #[inline]
    fn bool(&self, frame: &Frame, op: Operand) -> Result<bool, Fault> {
        self.get(frame, op)
            .as_bool()
            .ok_or_else(|| self.error(frame, RuntimeErrorKind::Invalid("expected a bool".into())))
    }

    #[inline]
    fn entity(&self, frame: &Frame, op: Operand) -> Result<u64, Fault> {
        match self.get(frame, op) {
            Value::Entity(bits) => Ok(bits),
            _ => Err(self.error(
                frame,
                RuntimeErrorKind::Invalid("expected an entity".into()),
            )),
        }
    }

    #[inline]
    fn args(&self, frame: &Frame, ops: &[Operand]) -> Vec<Value> {
        ops.iter().map(|op| self.get(frame, *op)).collect()
    }

    #[inline]
    fn name(&self, id: crate::compile::NameId) -> &str {
        &self.program.graph.names[id.0 as usize]
    }

    /// Runs `frame` until its chain ends, it returns, or it suspends. An event graph's
    /// registers move into the frame while it runs (one place to read and write them) and go
    /// back to the instance when it stops, suspends, or runs another event of the graph.
    fn run(&mut self, instance: &mut Instance, frame: &mut Frame) -> Result<Outcome, Fault> {
        let body = frame.body as usize;
        let graph = matches!(self.program.graph.bodies[body].kind, BodyKind::EventGraph);
        if graph {
            frame.locals = std::mem::take(&mut instance.ubergraphs[body]);
        }
        self.depth += 1;
        let result = if self.depth > MAX_CALL_DEPTH {
            Err(self.error(frame, RuntimeErrorKind::CallDepth))
        } else {
            self.run_inner(instance, frame)
        };
        self.depth -= 1;
        // A suspended frame already gave its registers back.
        if graph && !matches!(result, Ok(Outcome::Suspended)) {
            instance.ubergraphs[body] = std::mem::take(&mut frame.locals);
        }
        result
    }

    fn run_inner(&mut self, instance: &mut Instance, frame: &mut Frame) -> Result<Outcome, Fault> {
        let program = self.program;
        let body = &program.graph.bodies[frame.body as usize];
        loop {
            if self.budget == 0 {
                return Err(self.error(frame, RuntimeErrorKind::Budget));
            }
            self.budget -= 1;
            let Some(instr) = body.code.get(frame.pc as usize) else {
                return Err(self.error(
                    frame,
                    RuntimeErrorKind::Invalid("ran past the end of the code".into()),
                ));
            };
            let mut next = frame.pc + 1;
            match instr {
                Instr::Copy { dst, src } => {
                    let value = self.get(frame, *src);
                    Self::set(frame, *dst, value);
                }
                Instr::Math {
                    func,
                    kind,
                    args,
                    outs,
                } => {
                    if let [x, y] = &**args {
                        let (a, b) = (self.get(frame, *x), self.get(frame, *y));
                        if let Some(result) = math::binary(*func, &a, &b) {
                            let value =
                                result.map_err(|e| self.error(frame, RuntimeErrorKind::Math(e)))?;
                            Self::set(frame, outs[0], value);
                            frame.pc = next;
                            continue;
                        }
                    }
                    let mut values: [Value; 4] = Default::default();
                    for (slot, op) in values.iter_mut().zip(args.iter()) {
                        *slot = self.get(frame, *op);
                    }
                    let values = &values[..args.len().min(4)];
                    if *func == MathFn::Break {
                        let (parts, count) = values
                            .first()
                            .ok_or_else(|| "`Break` needs a value".to_owned())
                            .and_then(math::break_value)
                            .map_err(|e| self.error(frame, RuntimeErrorKind::Invalid(e)))?;
                        for (out, part) in outs.iter().zip(&parts[..count]) {
                            Self::set(frame, *out, Value::F32(*part));
                        }
                    } else {
                        let value = math::math(*func, *kind, values)
                            .map_err(|e| self.error(frame, RuntimeErrorKind::Math(e)))?;
                        if let Some(out) = outs.first() {
                            Self::set(frame, *out, value);
                        }
                    }
                }
                Instr::Convert { to, dst, src, .. } => {
                    let value = math::convert(*to, &self.get(frame, *src))
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Invalid(e)))?;
                    Self::set(frame, *dst, value);
                }
                Instr::Select {
                    dst,
                    index,
                    options,
                } => {
                    let index = self.get(frame, *index).as_i32().unwrap_or(0);
                    let last = options.len().saturating_sub(1);
                    let at = usize::try_from(index).unwrap_or(0).min(last);
                    let value = self.get(frame, options[at]);
                    Self::set(frame, *dst, value);
                }
                Instr::ArrayLen { dst, array } => {
                    let len = match self.get(frame, *array) {
                        Value::Array(items) => items.len(),
                        _ => {
                            return Err(self.error(
                                frame,
                                RuntimeErrorKind::Invalid("expected an array".into()),
                            ));
                        }
                    };
                    Self::set(
                        frame,
                        *dst,
                        Value::I32(i32::try_from(len).unwrap_or(i32::MAX)),
                    );
                }
                Instr::ArrayGet { dst, array, index } => {
                    let Value::Array(items) = self.get(frame, *array) else {
                        return Err(self
                            .error(frame, RuntimeErrorKind::Invalid("expected an array".into())));
                    };
                    let index = self.get(frame, *index).as_i32().unwrap_or(-1);
                    let item = usize::try_from(index)
                        .ok()
                        .and_then(|i| items.get(i))
                        .cloned()
                        .ok_or_else(|| {
                            self.error(
                                frame,
                                RuntimeErrorKind::IndexOutOfRange {
                                    index,
                                    len: items.len(),
                                },
                            )
                        })?;
                    Self::set(frame, *dst, item);
                }
                Instr::LoadVar { dst, slot } => {
                    let value = instance.variables[*slot as usize].clone();
                    Self::set(frame, *dst, value);
                }
                Instr::StoreVar { slot, src } => {
                    instance.variables[*slot as usize] = self.get(frame, *src);
                }
                Instr::Jump { target } => next = target.0,
                Instr::JumpIf { cond, target } => {
                    if self.bool(frame, *cond)? {
                        next = target.0;
                    }
                }
                Instr::JumpIfNot { cond, target } => {
                    if !self.bool(frame, *cond)? {
                        next = target.0;
                    }
                }
                Instr::Switch {
                    value,
                    cases,
                    default,
                } => {
                    let value = self.get(frame, *value);
                    next = cases
                        .iter()
                        .find(|(c, _)| program.constants[c.0 as usize] == value)
                        .map_or(default.0, |(_, label)| label.0);
                }
                Instr::CallLocal { target } => {
                    if frame.stack.len() >= MAX_CALL_DEPTH {
                        return Err(self.error(frame, RuntimeErrorKind::CallDepth));
                    }
                    frame.stack.push(next);
                    next = target.0;
                }
                Instr::Ret => match frame.stack.pop() {
                    Some(back) => next = back,
                    None => {
                        let outputs = match &body.kind {
                            BodyKind::Function { outputs, .. } => {
                                outputs.iter().map(Value::default_for).collect()
                            }
                            BodyKind::EventGraph => Vec::new(),
                        };
                        return Ok(Outcome::Done(outputs));
                    }
                },
                Instr::LoopGuard { counter, max } => {
                    let count = match &frame.locals[counter.0 as usize] {
                        Value::U32(n) => n.saturating_add(1),
                        _ => 1,
                    };
                    if count > *max {
                        return Err(self.error(frame, RuntimeErrorKind::LoopLimit(*max)));
                    }
                    Self::set(frame, *counter, Value::U32(count));
                }
                Instr::Call {
                    function,
                    args,
                    outs,
                } => {
                    let values = self.args(frame, args);
                    let outputs = self.call_function(instance, *function as usize, &values)?;
                    for (out, value) in outs.iter().zip(outputs) {
                        Self::set(frame, *out, value);
                    }
                }
                Instr::CallEvent { event, args } => {
                    let values = self.args(frame, args);
                    let own = frame.body as usize;
                    let graph = matches!(body.kind, BodyKind::EventGraph);
                    if graph {
                        instance.ubergraphs[own] = std::mem::take(&mut frame.locals);
                    }
                    let result = self.fire(instance, *event as usize, &values);
                    if graph {
                        frame.locals = std::mem::take(&mut instance.ubergraphs[own]);
                    }
                    result?;
                }
                Instr::CallNative { name, args, out } => {
                    let values = self.args(frame, args);
                    let name = self.name(*name).to_owned();
                    let result = self
                        .host
                        .call_native(&name, &values)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                    if let (Some(out), Some(value)) = (out, result) {
                        Self::set(frame, *out, value);
                    }
                }
                Instr::CallComponent {
                    component,
                    function,
                    target,
                    args,
                    outs,
                } => {
                    let target = self.entity(frame, *target)?;
                    let values = self.args(frame, args);
                    let (component, function) = (
                        self.name(*component).to_owned(),
                        self.name(*function).to_owned(),
                    );
                    let results = self
                        .host
                        .call_component(target, &component, &function, &values)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                    for (out, value) in outs.iter().zip(results) {
                        Self::set(frame, *out, value);
                    }
                }
                Instr::CallLibrary {
                    library,
                    function,
                    args,
                    outs,
                } => {
                    let values = self.args(frame, args);
                    let (library, function) = (
                        self.name(*library).to_owned(),
                        self.name(*function).to_owned(),
                    );
                    let results = self
                        .host
                        .call_library(&library, &function, &values)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                    for (out, value) in outs.iter().zip(results) {
                        Self::set(frame, *out, value);
                    }
                }
                Instr::GetField {
                    component,
                    field,
                    target,
                    dst,
                } => {
                    let target = self.entity(frame, *target)?;
                    let (component, field) = (
                        self.name(*component).to_owned(),
                        self.name(*field).to_owned(),
                    );
                    let value = self
                        .host
                        .get_field(target, &component, &field)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                    Self::set(frame, *dst, value);
                }
                Instr::SetField {
                    component,
                    field,
                    target,
                    src,
                } => {
                    let target = self.entity(frame, *target)?;
                    let value = self.get(frame, *src);
                    let (component, field) = (
                        self.name(*component).to_owned(),
                        self.name(*field).to_owned(),
                    );
                    self.host
                        .set_field(target, &component, &field, &value)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                }
                Instr::Net { query, target, dst } => {
                    let answer = match query {
                        NetQuery::IsServer => self.host.is_server(),
                        NetQuery::HasAuthority => {
                            let target = self.entity(frame, *target)?;
                            self.host.has_authority(target)
                        }
                        NetQuery::IsLocallyControlled => {
                            let target = self.entity(frame, *target)?;
                            self.host.is_locally_controlled(target)
                        }
                    };
                    Self::set(frame, *dst, Value::Bool(answer));
                }
                Instr::CallRpc {
                    component,
                    function,
                    target,
                    args,
                    local,
                } => {
                    let target = self.entity(frame, *target)?;
                    let values = self.args(frame, args);
                    let component = component.map(|c| self.name(c).to_owned());
                    let function = self.name(*function).to_owned();
                    let run_here = self
                        .host
                        .call_rpc(target, component.as_deref(), &function, &values)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                    match (run_here, local) {
                        (true, Some(LocalCall::Function(index))) => {
                            self.call_function(instance, *index as usize, &values)?;
                        }
                        (true, Some(LocalCall::Event(event))) => {
                            let own = frame.body as usize;
                            let graph = matches!(body.kind, BodyKind::EventGraph);
                            if graph {
                                instance.ubergraphs[own] = std::mem::take(&mut frame.locals);
                            }
                            let result = self.fire(instance, *event as usize, &values);
                            if graph {
                                frame.locals = std::mem::take(&mut instance.ubergraphs[own]);
                            }
                            result?;
                        }
                        _ => {}
                    }
                }
                Instr::Return { values } => {
                    return Ok(Outcome::Done(self.args(frame, values)));
                }
                Instr::WaitSeconds { seconds } => {
                    let seconds = self.get(frame, *seconds).as_f32().unwrap_or(0.0);
                    let resume = if seconds > 0.0 {
                        Resume::At(instance.time + f64::from(seconds))
                    } else {
                        Resume::NextTick(instance.ticks)
                    };
                    return Ok(self.suspend(instance, frame, next, resume));
                }
                Instr::WaitTick => {
                    let resume = Resume::NextTick(instance.ticks);
                    return Ok(self.suspend(instance, frame, next, resume));
                }
                Instr::WaitElapsed { dst } => {
                    let elapsed = Value::F32(frame.elapsed);
                    Self::set(frame, *dst, elapsed);
                }
            }
            frame.pc = next;
        }
    }

    /// Suspends the frame to continue at `next`. An event that reaches a wait another run of
    /// the same event is already suspended at ends there instead (like Unreal's Delay, a
    /// pending wait isn't restarted or doubled).
    fn suspend(
        &self,
        instance: &mut Instance,
        frame: &mut Frame,
        next: u32,
        resume: Resume,
    ) -> Outcome {
        if matches!(self.body(frame.body).kind, BodyKind::EventGraph) {
            instance.ubergraphs[frame.body as usize] = std::mem::take(&mut frame.locals);
        }
        let waiting_here = instance
            .suspended
            .iter()
            .any(|s| s.frame.body == frame.body && s.frame.pc == next);
        if !waiting_here {
            frame.pc = next;
            instance.suspended.push(Suspended {
                frame: std::mem::take(frame),
                resume,
                since: instance.time,
            });
        }
        Outcome::Suspended
    }
}
