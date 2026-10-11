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
//! - [`resume`] continues a run a breakpoint or step paused (see [`debug`]).
//!
//! Each of those gets [`INSTRUCTION_BUDGET`] instructions; running out, a While loop passing
//! its cap, calls nesting past [`MAX_CALL_DEPTH`], division by zero, an array index out of
//! range and host failures stop the event with a [`RuntimeError`] naming the node. The
//! instance stays usable: the event's work so far is kept, and later events run normally.

mod arrays;
mod collections;
mod condition;
pub mod debug;
mod flow;
mod math;
mod mathf;
mod strings;
mod structs;
mod timers;
mod value;

use std::fmt;

use ackee_reflect::PropertyValue;

pub use debug::{
    BreakHandler, Breakpoint, Condition, Debugger, HitCount, NodeTime, Scope, StackEntry, StepMode,
    StopReason, SyncStop, TraceEntry,
};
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

    /// Raises one of the graph component's declared events with its arguments.
    fn emit_event(&mut self, event: &str, _args: &[Value]) -> Result<(), String> {
        Err(format!("this host can't raise `{event}`"))
    }

    /// Binds (or unbinds) the graph's custom event `handler` to `event` of `component` on
    /// the entity `source` (0 for this one).
    fn bind_event(
        &mut self,
        _bind: bool,
        _source: u64,
        _component: &str,
        event: &str,
        _handler: &str,
    ) -> Result<(), String> {
        Err(format!("this host can't bind to `{event}`"))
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
    /// The slot of the timer table, for a graph with timers.
    timers: Option<usize>,
    constants: Vec<Value>,
    registers: Vec<Vec<Value>>,
    /// Per body, per instruction: the node whose code starts there.
    stops: Vec<Vec<Option<crate::asset::NodeId>>>,
}

impl Program {
    pub fn new(graph: CompiledGraph) -> Self {
        let constants: Vec<Value> = graph.constants.iter().map(Value::from).collect();
        let registers = graph
            .bodies
            .iter()
            .map(|b| {
                let mut registers: Vec<Value> =
                    b.registers.iter().map(Value::default_for_slot).collect();
                // Pure nodes of constants were computed when compiled.
                for (reg, constant) in &b.initial {
                    registers[reg.0 as usize] = constants[constant.0 as usize].clone();
                }
                registers
            })
            .collect();
        let stops = graph
            .bodies
            .iter()
            .map(|b| {
                let mut at = vec![None; b.code.len()];
                for (label, origin) in &b.stops {
                    if let Some(slot) = at.get_mut(label.0 as usize) {
                        *slot = Some(origin.node);
                    }
                }
                at
            })
            .collect();
        Self {
            timers: timers::slot(&graph),
            graph,
            constants,
            registers,
            stops,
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
            fixed_ticks: 0,
            debug: None,
            spare: Vec::new(),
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
    /// On the next fixed tick after the one it suspended in ([`fixed_tick`]).
    NextFixedTick(u64),
}

#[derive(Debug, Clone, Default)]
struct Frame {
    body: u16,
    pc: u32,
    /// Return addresses of local chain calls.
    stack: Vec<u32>,
    /// A function's registers, or an event graph's while this frame holds them.
    locals: Vec<Value>,
    /// Seconds between the last suspension and resuming.
    elapsed: f32,
    /// An event graph's registers live in the instance (they persist between events) and move
    /// into the frame running that graph; they go back whenever the frame stops running.
    holding: bool,
    /// For a function the graph called itself: the caller's registers for its outputs.
    returns: Option<Box<[Reg]>>,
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
    fixed_ticks: u64,
    debug: Option<Box<Debugger>>,
    /// A call stack kept between runs, so running an event doesn't allocate one.
    spare: Vec<Frame>,
}

impl Instance {
    /// The debugger, turning debugging on.
    pub fn debugger_mut(&mut self) -> &mut Debugger {
        self.debug.get_or_insert_with(Default::default)
    }

    /// The debugger, if debugging is on.
    pub fn debugger(&self) -> Option<&Debugger> {
        self.debug.as_deref()
    }

    /// Turns debugging off. A paused run is dropped: its event ends where it stopped.
    pub fn stop_debugging(&mut self) {
        self.debug = None;
    }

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
    /// Stopped by the debugger.
    Paused,
}

/// Why a frame stopped running its instructions.
enum Transfer {
    /// It calls one of the graph's functions or custom events (boxed: calls are rarer than
    /// returns, and a small result keeps every run fast).
    Call(Box<Call>),
    /// It finished.
    Return(Vec<Value>),
    /// A latent node: continue at `next` later. `retrigger`: a run already waiting there
    /// starts its wait over (instead of this run ending).
    Wait {
        next: u32,
        resume: Resume,
        retrigger: bool,
    },
    /// The debugger stops here.
    Pause,
}

/// Where a frame goes after an instruction [`Exec::step`] ran.
enum Flow {
    Next(u32),
    Transfer(Transfer),
}

impl Flow {
    /// The next instruction after a step that can't transfer (math).
    fn next(self) -> u32 {
        match self {
            Flow::Next(at) => at,
            Flow::Transfer(_) => unreachable!("math doesn't transfer"),
        }
    }
}

enum Call {
    Function {
        function: usize,
        args: Vec<Value>,
        outs: Box<[Reg]>,
    },
    Event {
        event: usize,
        args: Vec<Value>,
    },
}

struct Exec<'a> {
    program: &'a Program,
    host: &'a mut dyn Host,
    budget: u32,
    /// Whether the debugger may pause the run (nobody is waiting for its outputs).
    pausable: bool,
    /// Where a resumed run paused, so it doesn't stop there again at once.
    resumed_at: Option<(u16, u32)>,
}

impl<'a> Exec<'a> {
    fn new(program: &'a Program, host: &'a mut dyn Host, pausable: bool) -> Self {
        Self {
            program,
            host,
            budget: INSTRUCTION_BUDGET,
            pausable,
            resumed_at: None,
        }
    }
}

/// Runs event `event` (an index into the graph's events) with its arguments.
pub fn fire(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    event: usize,
    args: &[Value],
) -> Result<(), RuntimeError> {
    let mut exec = Exec::new(program, host, true);
    exec.fire(instance, event, args).map_err(|e| *e)
}

/// Runs an animation graph's `Evaluate` event for one tick. The graph reads its parameters
/// ([`Instance::variable`] and [`Instance::set_variable`]) and calls the host's `anim.*`
/// functions, ending with `anim.output`; what the host does with the pose it has built is the
/// engine's business. Does nothing (and is not an error) for a graph without the event, which
/// only a graph of another kind can be.
pub fn evaluate(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    delta_seconds: f32,
) -> Result<(), RuntimeError> {
    let Some(event) = program.event(&EventOp::Evaluate) else {
        return Ok(());
    };
    fire(program, instance, host, event, &[Value::F32(delta_seconds)])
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
    let mut exec = Exec::new(program, host, false);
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
    let mut exec = Exec::new(program, host, false);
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
    exec.pausable = true;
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
    let mut errors = resume_ready(program, instance, host, false);
    errors.extend(timers::run(program, instance, host, delta_seconds.max(0.0)));
    errors
}

/// Counts a fixed tick and resumes every event waiting for one (`latent.WaitUntil` asks its
/// condition once per fixed tick), in the order they suspended. The host calls it on each
/// fixed step, before the graph's `FixedTick` event.
pub fn fixed_tick(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
) -> Vec<RuntimeError> {
    instance.fixed_ticks += 1;
    resume_ready(program, instance, host, true)
}

/// Resumes the suspended events whose wait is over: those waiting for a fixed tick when
/// `fixed`, every other kind otherwise.
fn resume_ready(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    fixed: bool,
) -> Vec<RuntimeError> {
    if instance.suspended.is_empty() {
        return Vec::new();
    }
    let waiting = std::mem::take(&mut instance.suspended);
    let mut still = Vec::new();
    let mut errors = Vec::new();
    for mut suspended in waiting {
        let ready = match suspended.resume {
            Resume::At(time) => !fixed && instance.time >= time,
            Resume::NextTick(tick) => !fixed && instance.ticks > tick,
            Resume::NextFixedTick(tick) => fixed && instance.fixed_ticks > tick,
        };
        if !ready {
            still.push(suspended);
            continue;
        }
        suspended.frame.elapsed = (instance.time - suspended.since) as f32;
        let mut exec = Exec::new(program, &mut *host, true);
        if let Err(error) = exec.run_one(instance, &mut suspended.frame) {
            errors.push(*error);
        }
    }
    // Frames that suspended while resuming are already in the list; the older ones go first.
    still.append(&mut instance.suspended);
    instance.suspended = still;
    errors
}

/// What [`resume`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resumed {
    /// Nothing was paused.
    NotPaused,
    /// It stopped again.
    Paused,
    /// The run ended (or waits at a latent node).
    Finished,
}

/// Continues the instance's paused run: to its end or the next breakpoint
/// ([`StepMode::Continue`]), or to the next node the step asks for.
pub fn resume(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    mode: StepMode,
) -> Result<Resumed, RuntimeError> {
    let Some(debug) = instance.debug.as_deref_mut() else {
        return Ok(Resumed::NotPaused);
    };
    let Some(frames) = debug.paused.take() else {
        return Ok(Resumed::NotPaused);
    };
    debug.step = (mode != StepMode::Continue).then_some(debug::Step {
        mode,
        depth: frames.len(),
    });
    // A run stopped by a write stopped between nodes: the next node's own stop is still due.
    let wrote = matches!(debug.reason.take(), Some(StopReason::Write { .. }));
    let top = frames.last().map(|f| (f.body, f.pc)).filter(|_| !wrote);
    let mut exec = Exec::new(program, host, true);
    exec.resumed_at = top;
    let result = exec.run(instance, frames, None);
    let paused = matches!(result, Ok(Outcome::Paused));
    if !paused && let Some(debug) = instance.debug.as_deref_mut() {
        debug.step = None;
    }
    match result {
        Ok(Outcome::Paused) => Ok(Resumed::Paused),
        Ok(_) => Ok(Resumed::Finished),
        Err(error) => Err(*error),
    }
}

/// The latent engine calls the instance's suspended runs are waiting on, in the order they
/// suspended: each one's engine function and the arguments its poll and its cancel take (the
/// handle its start answered, then the node's arguments again; see
/// [`crate::latent_cancel_name`]).
///
/// A host that drops an instance -- its entity despawned, its component removed, its module
/// reloaded -- cancels these, so work that outlives its polls (a path being walked, a montage
/// playing) ends with the graph that asked for it rather than being left to nobody.
pub fn waiting_natives(program: &Program, instance: &Instance) -> Vec<(String, Vec<Value>)> {
    instance
        .suspended
        .iter()
        .filter_map(|waiting| {
            let frame = &waiting.frame;
            let body = program.graph.bodies.get(usize::from(frame.body))?;
            // A latent node resumes at its poll, the instruction after its wait.
            let Instr::CallNative { name, args, .. } = body.code.get(frame.pc as usize)? else {
                return None;
            };
            let poll = program.graph.names.get(name.0 as usize)?;
            let native = poll.strip_suffix(&crate::registry::latent_poll_name(""))?;
            // A suspended event graph's registers are back in the instance.
            let registers = match frame.holding {
                true => &frame.locals,
                false => instance.ubergraphs.get(usize::from(frame.body))?,
            };
            let values = args
                .iter()
                .map(|op| match op {
                    Operand::Const(c) => program.constants.get(c.0 as usize).cloned(),
                    Operand::Reg(r) => registers.get(usize::from(r.0)).cloned(),
                })
                .collect::<Option<Vec<Value>>>()?;
            Some((native.to_owned(), values))
        })
        .collect()
}

/// Where the instance's paused run is: its call stack, innermost frame first.
pub fn paused_stack(program: &Program, instance: &Instance) -> Option<Vec<StackEntry>> {
    let debug = instance.debug.as_deref()?;
    let frames = debug.paused.as_ref()?;
    // Stopped by a write, the innermost frame is just past the writing instruction.
    let wrote = matches!(debug.reason, Some(StopReason::Write { .. }));
    Some(
        frames
            .iter()
            .rev()
            .enumerate()
            .map(|(i, frame)| {
                let body = &program.graph.bodies[frame.body as usize];
                let node = if i == 0 && !wrote {
                    program.stops[frame.body as usize]
                        .get(frame.pc as usize)
                        .copied()
                        .flatten()
                } else {
                    None
                }
                .unwrap_or_else(|| {
                    let pc = if i == 0 && !wrote {
                        frame.pc
                    } else {
                        frame.pc.saturating_sub(1)
                    };
                    body.origins
                        .get(pc as usize)
                        .map_or(crate::asset::NodeId(0), |o| o.node)
                });
                StackEntry {
                    section: body.section.clone(),
                    node,
                }
            })
            .collect(),
    )
}

/// The last value of a node's output pin: from the paused run's innermost frame of that
/// function or event graph, or (for event graphs, whose registers persist) from the instance.
pub fn pin_value(
    program: &Program,
    instance: &Instance,
    section: &Section,
    node: crate::asset::NodeId,
    pin: &str,
) -> Option<Value> {
    let body_index = program
        .graph
        .bodies
        .iter()
        .position(|b| &b.section == section)?;
    let body = &program.graph.bodies[body_index];
    let reg = body
        .pins
        .iter()
        .find(|p| p.node == node && p.pin == pin)?
        .reg;
    if matches!(body.kind, BodyKind::EventGraph) {
        return instance.ubergraphs[body_index].get(reg.0 as usize).cloned();
    }
    instance
        .debug
        .as_deref()?
        .paused
        .as_ref()?
        .iter()
        .rev()
        .find(|f| f.body as usize == body_index)?
        .locals
        .get(reg.0 as usize)
        .cloned()
}

/// A math operation on constants, computed as a run would: what the compiler folds pure nodes
/// of constants with. `None` for the operations a run treats specially (several results,
/// random streams) and for errors, which the node then raises when it runs.
pub(crate) fn fold_math(
    func: MathFn,
    kind: ackee_reflect::PropertyType,
    values: &[Value],
) -> Option<Value> {
    if func == MathFn::MapFind
        || func == MathFn::Break
        || func.is_random()
        || strings::parse(func, values).is_some()
    {
        return None;
    }
    math::math(func, kind, values).ok()
}

/// A variable's slot (its place in the graph's variable order), for
/// [`Debugger::set_data_breakpoint`].
pub fn variable_slot(program: &Program, name: &str) -> Option<usize> {
    program.graph.variables.iter().position(|v| v.name == name)
}

/// What an expression ([`Condition`] syntax) is worth now: in the paused run's innermost
/// frame, or else with the registers of event graph `section` (they persist between events)
/// or the variables alone. The debugger's watches.
pub fn watch(
    program: &Program,
    instance: &Instance,
    section: Option<&Section>,
    expression: &str,
) -> Result<Value, String> {
    let condition = Condition::parse(expression)?;
    let paused = instance
        .debug
        .as_deref()
        .and_then(|d| d.paused.as_ref())
        .and_then(|frames| frames.last());
    let (body, locals): (Option<u16>, Option<&[Value]>) = match paused {
        Some(frame) => {
            let locals = if frame.holding
                || !matches!(
                    program.graph.bodies[frame.body as usize].kind,
                    BodyKind::EventGraph
                ) {
                &frame.locals[..]
            } else {
                &instance.ubergraphs[frame.body as usize][..]
            };
            (Some(frame.body), Some(locals))
        }
        None => {
            match section.and_then(|s| program.graph.bodies.iter().position(|b| &b.section == s)) {
                Some(index) if matches!(program.graph.bodies[index].kind, BodyKind::EventGraph) => {
                    (Some(index as u16), Some(&instance.ubergraphs[index][..]))
                }
                _ => (None, None),
            }
        }
    };
    condition.value(&FrameScope {
        program,
        variables: &instance.variables,
        body,
        locals,
    })
}

/// A frame's pins and the instance's variables, for conditions and watches.
struct FrameScope<'a> {
    program: &'a Program,
    variables: &'a [Value],
    body: Option<u16>,
    locals: Option<&'a [Value]>,
}

impl FrameScope<'_> {
    fn slots(&self) -> &[crate::compile::PinSlot] {
        self.body
            .map_or(&[][..], |b| &self.program.graph.bodies[b as usize].pins[..])
    }

    fn register(&self, reg: Reg) -> Result<Value, String> {
        self.locals
            .and_then(|l| l.get(reg.0 as usize))
            .cloned()
            .ok_or_else(|| "the pin has no value here".to_owned())
    }
}

impl Scope for FrameScope<'_> {
    fn name(&self, name: &str) -> Result<Value, String> {
        if let Some(slot) = variable_slot(self.program, name) {
            return Ok(self.variables[slot].clone());
        }
        let mut found = self.slots().iter().filter(|p| p.pin == name);
        match (found.next(), found.next()) {
            (Some(slot), None) => self.register(slot.reg),
            (Some(a), Some(b)) => Err(format!(
                "nodes {} and {} both have `{name}`: write `#{}.{name}`",
                a.node.0, b.node.0, a.node.0
            )),
            _ => Err(format!("no variable or pin here is named `{name}`")),
        }
    }

    fn pin(&self, node: crate::asset::NodeId, pin: &str) -> Result<Value, String> {
        let slot = self
            .slots()
            .iter()
            .find(|p| p.node == node && p.pin == pin)
            .ok_or_else(|| format!("node {} has no value output `{pin}` here", node.0))?;
        self.register(slot.reg)
    }
}

#[cold]
#[inline(never)]
fn no_event(event: usize) -> Fault {
    Box::new(RuntimeError {
        kind: RuntimeErrorKind::Invalid(format!("no event {event}")),
        section: Section::Asset,
        origin: Origin {
            node: crate::asset::NodeId(0),
            inner: None,
        },
        pc: 0,
    })
}

impl Exec<'_> {
    #[inline]
    fn body(&self, index: u16) -> &Body {
        &self.program.graph.bodies[index as usize]
    }

    #[cold]
    #[inline(never)]
    fn arity_error(&self, frame: &Frame, what: &str, takes: usize, got: usize) -> Fault {
        self.error(
            frame,
            RuntimeErrorKind::Invalid(format!("the {what} takes {takes} argument(s), got {got}")),
        )
    }

    #[cold]
    #[inline(never)]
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

    /// Runs an event. Written out rather than as [`Exec::event_frame`] and [`Exec::run_one`]:
    /// every component's every frame comes through here, and the frame is built in place.
    fn fire(&mut self, instance: &mut Instance, event: usize, args: &[Value]) -> Result<(), Fault> {
        let Some(entry) = self.program.graph.events.get(event) else {
            return Err(no_event(event));
        };
        let mut frame = Frame {
            body: entry.body,
            pc: entry.entry.0,
            ..Frame::default()
        };
        if args.len() != entry.params.len() {
            return Err(self.arity_error(&frame, "event", entry.params.len(), args.len()));
        }
        std::mem::swap(
            &mut frame.locals,
            &mut instance.ubergraphs[entry.body as usize],
        );
        frame.holding = true;
        for (reg, arg) in entry.params.iter().zip(args) {
            frame.locals[reg.0 as usize].clone_from(arg);
        }
        let result = self.run_frame(instance, &mut frame, 1);
        if instance.debug.is_some() {
            Self::stop_timing(instance);
        }
        match result {
            Ok(Transfer::Return(_)) => {
                Self::release(instance, &mut frame);
                self.event_done(instance, entry.body, &[]);
                Ok(())
            }
            Ok(transfer) => {
                let mut frames = std::mem::take(&mut instance.spare);
                frames.push(std::mem::take(&mut frame));
                self.run(instance, frames, Some(transfer)).map(|_| ())
            }
            Err(error) => {
                Self::release(instance, &mut frame);
                Err(error)
            }
        }
    }

    /// A frame starting an event, its arguments written to the event graph's registers (so
    /// no frame may hold them).
    #[inline]
    fn event_frame(
        &self,
        instance: &mut Instance,
        event: usize,
        args: &[Value],
    ) -> Result<Frame, Fault> {
        let Some(entry) = self.program.graph.events.get(event) else {
            return Err(no_event(event));
        };
        let frame = Frame {
            body: entry.body,
            pc: entry.entry.0,
            ..Frame::default()
        };
        if args.len() != entry.params.len() {
            return Err(self.arity_error(&frame, "event", entry.params.len(), args.len()));
        }
        let registers = &mut instance.ubergraphs[entry.body as usize];
        for (reg, arg) in entry.params.iter().zip(args) {
            registers[reg.0 as usize] = arg.clone();
        }
        Ok(frame)
    }

    fn function_frame(&self, index: usize, args: &[Value]) -> Result<Frame, Fault> {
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
            return Err(self.arity_error(&frame, "function", params.len(), args.len()));
        }
        for (reg, arg) in params.iter().zip(args) {
            frame.locals[reg.0 as usize] = arg.clone();
        }
        Ok(frame)
    }

    fn call_function(
        &mut self,
        instance: &mut Instance,
        index: usize,
        args: &[Value],
    ) -> Result<Vec<Value>, Fault> {
        let mut frame = self.function_frame(index, args)?;
        match self.run_one(instance, &mut frame)? {
            Outcome::Done(outputs) => Ok(outputs),
            Outcome::Suspended | Outcome::Paused => Ok(Vec::new()),
        }
    }

    #[inline]
    fn is_graph(&self, body: u16) -> bool {
        matches!(self.body(body).kind, BodyKind::EventGraph)
    }

    /// Moves an event graph's registers into the frame about to run it.
    #[inline]
    fn acquire(&self, instance: &mut Instance, frame: &mut Frame) {
        if !frame.holding && self.is_graph(frame.body) {
            // Swapped, not assigned: an event graph's frame holds no registers of its own, and
            // nothing needs dropping.
            std::mem::swap(
                &mut frame.locals,
                &mut instance.ubergraphs[frame.body as usize],
            );
            frame.holding = true;
        }
    }

    /// An event graph's run finished: its pure nodes' shared values (strings, arrays) are
    /// cleared, unless another run of that graph is still under way (in this call stack,
    /// waiting or paused) and might read one again before re-running its node.
    #[inline]
    fn event_done(&self, instance: &mut Instance, body: u16, stack: &[Frame]) {
        if !self.program.graph.bodies[body as usize].scratch.is_empty() {
            self.clear_scratch(instance, body, stack);
        }
    }

    #[cold]
    #[inline(never)]
    fn clear_scratch(&self, instance: &mut Instance, body: u16, stack: &[Frame]) {
        let program = self.program;
        let scratch = &program.graph.bodies[body as usize].scratch;
        if !self.is_graph(body)
            || stack.iter().any(|f| f.body == body)
            || instance.suspended.iter().any(|s| s.frame.body == body)
            || instance
                .debug
                .as_deref()
                .is_some_and(|d| d.paused.is_some())
        {
            return;
        }
        let registers = &mut instance.ubergraphs[body as usize];
        if registers.is_empty() {
            return;
        }
        for reg in scratch {
            registers[reg.0 as usize].clone_from(&program.registers[body as usize][reg.0 as usize]);
        }
    }

    /// Gives an event graph's registers back to the instance.
    #[inline]
    fn release(instance: &mut Instance, frame: &mut Frame) {
        if frame.holding {
            std::mem::swap(
                &mut instance.ubergraphs[frame.body as usize],
                &mut frame.locals,
            );
            frame.holding = false;
        }
    }

    /// Runs a call stack (the graph's own events and functions calling each other) until the
    /// outermost frame finishes, waits at a latent node, or the debugger pauses it. A custom
    /// event the graph runs that waits lets its caller continue.
    fn run(
        &mut self,
        instance: &mut Instance,
        mut frames: Vec<Frame>,
        pending: Option<Transfer>,
    ) -> Result<Outcome, Fault> {
        let result = self.run_frames(instance, &mut frames, pending);
        if result.is_err() {
            for frame in frames.iter_mut().rev() {
                Self::release(instance, frame);
            }
        }
        frames.clear();
        if frames.capacity() > instance.spare.capacity() {
            instance.spare = frames;
        }
        result
    }

    /// [`Exec::run`] from one frame. A frame that runs to the end without calling the graph's
    /// own functions (most events) needs no call stack.
    #[inline]
    fn run_one(&mut self, instance: &mut Instance, frame: &mut Frame) -> Result<Outcome, Fault> {
        self.acquire(instance, frame);
        let result = self.run_frame(instance, frame, 1);
        if instance.debug.is_some() {
            Self::stop_timing(instance);
        }
        let transfer = match result {
            Ok(transfer) => transfer,
            Err(error) => {
                Self::release(instance, frame);
                return Err(error);
            }
        };
        if let Transfer::Return(values) = transfer {
            Self::release(instance, frame);
            self.event_done(instance, frame.body, &[]);
            return Ok(Outcome::Done(values));
        }
        let mut frames = std::mem::take(&mut instance.spare);
        frames.push(std::mem::take(frame));
        self.run(instance, frames, Some(transfer))
    }

    fn run_frames(
        &mut self,
        instance: &mut Instance,
        frames: &mut Vec<Frame>,
        mut pending: Option<Transfer>,
    ) -> Result<Outcome, Fault> {
        loop {
            let depth = frames.len();
            let transfer = match pending.take() {
                Some(transfer) => transfer,
                None => {
                    let frame = frames.last_mut().expect("a run has a frame");
                    self.acquire(instance, frame);
                    let result = self.run_frame(instance, frame, depth);
                    if instance.debug.is_some() {
                        Self::stop_timing(instance);
                    }
                    result?
                }
            };
            match transfer {
                Transfer::Call(call) => {
                    let caller = frames.last_mut().expect("running");
                    Self::release(instance, caller);
                    if depth >= MAX_CALL_DEPTH {
                        return Err(self.error(caller, RuntimeErrorKind::CallDepth));
                    }
                    let callee = match *call {
                        Call::Function {
                            function,
                            args,
                            outs,
                        } => {
                            let mut callee = self.function_frame(function, &args)?;
                            callee.returns = Some(outs);
                            callee
                        }
                        Call::Event { event, args } => self.event_frame(instance, event, &args)?,
                    };
                    frames.push(callee);
                }
                Transfer::Return(values) => {
                    let mut done = frames.pop().expect("running");
                    Self::release(instance, &mut done);
                    self.event_done(instance, done.body, frames);
                    let Some(caller) = frames.last_mut() else {
                        return Ok(Outcome::Done(values));
                    };
                    if let Some(outs) = done.returns {
                        self.acquire(instance, caller);
                        for (out, value) in outs.iter().zip(values) {
                            Self::set(caller, *out, value);
                        }
                    }
                }
                Transfer::Wait {
                    next,
                    resume,
                    retrigger,
                } => {
                    let frame = frames.last().expect("running");
                    if !self.is_graph(frame.body) {
                        return Err(self.error(
                            frame,
                            RuntimeErrorKind::Invalid("a function can't wait".into()),
                        ));
                    }
                    let mut waiting = frames.pop().expect("running");
                    Self::release(instance, &mut waiting);
                    Self::suspend(instance, waiting, next, resume, retrigger);
                    if frames.is_empty() {
                        return Ok(Outcome::Suspended);
                    }
                }
                Transfer::Pause => {
                    for frame in frames.iter_mut() {
                        Self::release(instance, frame);
                    }
                    let debug = instance
                        .debug
                        .as_deref_mut()
                        .expect("only a debugged instance pauses");
                    debug.paused = Some(std::mem::take(frames));
                    return Ok(Outcome::Paused);
                }
            }
        }
    }

    /// Whether the debugger stops the run where `frame` is, recording the node in the trace
    /// (and timing it, when profiling).
    #[cold]
    #[inline(never)]
    fn stops_here(&mut self, instance: &mut Instance, frame: &Frame, depth: usize) -> bool {
        let Some(node) = self.program.stops[frame.body as usize]
            .get(frame.pc as usize)
            .copied()
            .flatten()
        else {
            return false;
        };
        if self.resumed_at.take() == Some((frame.body, frame.pc)) {
            return false;
        }
        let tick = instance.ticks;
        let program = self.program;
        let section = &program.graph.bodies[frame.body as usize].section;
        let Some(debug) = instance.debug.as_deref_mut() else {
            return false;
        };
        debug.record(tick, section, node);
        debug.time(Some((section, node)));
        let reason = if debug.step_wants(depth) {
            Some(StopReason::Step)
        } else if let Some(breakpoint) = debug.breakpoint(section, node) {
            let holds = match breakpoint.condition.clone() {
                None => Ok(true),
                Some(condition) => condition.holds(&FrameScope {
                    program,
                    variables: &instance.variables,
                    body: Some(frame.body),
                    locals: Some(&frame.locals),
                }),
            };
            let debug = instance.debug.as_deref_mut().expect("debugging");
            match holds {
                Ok(true) => debug.hit(section, node).then_some(StopReason::Breakpoint),
                Ok(false) => None,
                Err(error) => Some(StopReason::ConditionError(error)),
            }
        } else {
            None
        };
        match reason {
            Some(reason) => self.stop(instance, frame, depth, node, reason),
            None => false,
        }
    }

    /// The graph wrote variable `slot` (it held `old`): whether a data breakpoint stops the
    /// run there.
    #[cold]
    #[inline(never)]
    fn wrote(
        &mut self,
        instance: &mut Instance,
        frame: &Frame,
        depth: usize,
        slot: usize,
        old: Value,
    ) -> bool {
        if !instance
            .debug
            .as_deref()
            .is_some_and(|d| d.has_data_breakpoint(slot))
        {
            return false;
        }
        let body = &self.program.graph.bodies[frame.body as usize];
        let node = body
            .origins
            .get(frame.pc as usize)
            .map_or(crate::asset::NodeId(0), |o| o.node);
        let reason = StopReason::Write {
            variable: self.program.graph.variables[slot].name.clone(),
            old,
            new: instance.variables[slot].clone(),
        };
        self.stop(instance, frame, depth, node, reason)
    }

    /// Stops the run at `node` if it can wait; otherwise hands the stop to the break handler
    /// (which answers how to go on), or counts it missed.
    fn stop(
        &mut self,
        instance: &mut Instance,
        frame: &Frame,
        depth: usize,
        node: crate::asset::NodeId,
        reason: StopReason,
    ) -> bool {
        let program = self.program;
        let body = &program.graph.bodies[frame.body as usize];
        let debug = instance.debug.as_deref_mut().expect("debugging");
        if self.pausable && debug.paused.is_none() {
            debug.step = None;
            debug.reason = Some(reason);
            return true;
        }
        let Some(handler) = debug.handler.clone() else {
            debug.miss();
            return false;
        };
        debug.sync();
        let stop = SyncStop {
            section: body.section.clone(),
            node,
            reason,
            depth,
            pins: body
                .pins
                .iter()
                .filter_map(|p| {
                    let value = frame.locals.get(p.reg.0 as usize)?.clone();
                    Some((p.node, p.pin.clone(), value))
                })
                .collect(),
            variables: program
                .graph
                .variables
                .iter()
                .zip(&instance.variables)
                .map(|(v, value)| (v.name.clone(), value.clone()))
                .collect(),
        };
        let mode = (handler.0)(&stop);
        if let Some(debug) = instance.debug.as_deref_mut() {
            debug.step_from(mode, depth);
        }
        false
    }

    #[inline]
    fn get(&self, frame: &Frame, op: Operand) -> Value {
        match op {
            Operand::Const(c) => self.program.constants[c.0 as usize].clone(),
            Operand::Reg(r) => frame.locals[r.0 as usize].clone(),
        }
    }

    /// An operand's value in place.
    #[inline]
    fn peek<'f>(&'f self, frame: &'f Frame, op: Operand) -> &'f Value {
        match op {
            Operand::Const(c) => &self.program.constants[c.0 as usize],
            Operand::Reg(r) => &frame.locals[r.0 as usize],
        }
    }

    #[inline]
    fn set(frame: &mut Frame, r: Reg, value: Value) {
        frame.locals[r.0 as usize] = value;
    }

    #[inline]
    fn bool(&self, frame: &Frame, op: Operand) -> Result<bool, Fault> {
        self.peek(frame, op)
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

    /// Runs `frame`'s instructions (it holds its registers) until it calls, returns, waits,
    /// or the debugger stops it; `depth` is how many frames the run has.
    ///
    /// The loop handles the instructions most graphs spend their time in, reading operands in
    /// place; everything else goes through [`Exec::step`], which keeps this function small.
    /// The node timed last stops with its frame (profiling only).
    #[cold]
    #[inline(never)]
    fn stop_timing(instance: &mut Instance) {
        if let Some(debug) = instance.debug.as_deref_mut() {
            debug.time(None);
        }
    }

    /// A variable write while debugging: whether a data breakpoint stops the run after it.
    #[cold]
    #[inline(never)]
    fn store_debugged(
        &mut self,
        instance: &mut Instance,
        frame: &Frame,
        depth: usize,
        slot: u16,
        src: Operand,
    ) -> bool {
        let value = self.peek(frame, src).clone();
        let old = std::mem::replace(&mut instance.variables[slot as usize], value);
        instance
            .debug
            .as_deref()
            .is_some_and(Debugger::watches_writes)
            && self.wrote(instance, frame, depth, slot as usize, old)
    }

    fn run_frame(
        &mut self,
        instance: &mut Instance,
        frame: &mut Frame,
        depth: usize,
    ) -> Result<Transfer, Fault> {
        let program = self.program;
        let body = &program.graph.bodies[frame.body as usize];
        let debugging = instance.debug.is_some();
        loop {
            if debugging && self.stops_here(instance, frame, depth) {
                return Ok(Transfer::Pause);
            }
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
                    let value = self.peek(frame, *src).clone();
                    Self::set(frame, *dst, value);
                }
                Instr::Math {
                    func, args, outs, ..
                } if args.len() == 2 && outs.len() == 1 => {
                    match math::binary(*func, self.peek(frame, args[0]), self.peek(frame, args[1]))
                    {
                        Some(Ok(value)) => Self::set(frame, outs[0], value),
                        Some(Err(e)) => return Err(self.error(frame, RuntimeErrorKind::Math(e))),
                        None => next = self.step(instance, frame, instr, next)?.next(),
                    }
                }
                Instr::LoadVar { dst, slot } => {
                    let value = instance.variables[*slot as usize].clone();
                    Self::set(frame, *dst, value);
                }
                Instr::StoreVar { slot, src } => {
                    if debugging {
                        if self.store_debugged(instance, frame, depth, *slot, *src) {
                            frame.pc = next;
                            return Ok(Transfer::Pause);
                        }
                    } else {
                        instance.variables[*slot as usize] = self.peek(frame, *src).clone();
                    }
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
                Instr::CallLocal { target } => {
                    if frame.stack.len() >= MAX_CALL_DEPTH {
                        return Err(self.error(frame, RuntimeErrorKind::CallDepth));
                    }
                    frame.stack.push(next);
                    next = target.0;
                }
                Instr::Ret => match frame.stack.pop() {
                    Some(back) => next = back,
                    None => return Ok(Self::finished(body)),
                },
                _ => match self.step(instance, frame, instr, next)? {
                    Flow::Next(at) => next = at,
                    Flow::Transfer(transfer) => return Ok(transfer),
                },
            }
            frame.pc = next;
        }
    }

    /// What a body returns when it runs past its last `Ret`: a function's outputs at their
    /// zero values (a `Return` node gives the real ones).
    fn finished(body: &Body) -> Transfer {
        Transfer::Return(match &body.kind {
            BodyKind::Function { outputs, .. } => {
                outputs.iter().map(Value::default_for_slot).collect()
            }
            BodyKind::EventGraph => Vec::new(),
        })
    }

    /// Runs one instruction the loop in [`Exec::run_frame`] doesn't handle itself.
    #[inline(never)]
    fn step(
        &mut self,
        instance: &mut Instance,
        frame: &mut Frame,
        instr: &Instr,
        next: u32,
    ) -> Result<Flow, Fault> {
        let program = self.program;
        let mut next = next;
        match instr {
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
            Instr::Struct {
                op,
                fields,
                args,
                outs,
            } => {
                let values = self.args(frame, args);
                let results = structs::struct_op(*op, fields, &values)
                    .map_err(|e| self.error(frame, RuntimeErrorKind::Invalid(e)))?;
                for (out, value) in outs.iter().zip(results) {
                    Self::set(frame, *out, value);
                }
            }
            Instr::Enum {
                op,
                desc,
                src,
                outs,
            } => {
                let value = self.get(frame, *src);
                let results = structs::enum_op(*op, desc, &value)
                    .map_err(|e| self.error(frame, RuntimeErrorKind::Invalid(e)))?;
                for (out, value) in outs.iter().zip(results) {
                    Self::set(frame, *out, value);
                }
            }
            Instr::MakeArray { dst, items } => {
                let values = self.args(frame, items);
                Self::set(frame, *dst, Value::Array(std::sync::Arc::new(values)));
            }
            Instr::ArrayLen { dst, array } => {
                let len = match self.get(frame, *array) {
                    Value::Array(items) => items.len(),
                    _ => {
                        return Err(self
                            .error(frame, RuntimeErrorKind::Invalid("expected an array".into())));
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
                    return Err(
                        self.error(frame, RuntimeErrorKind::Invalid("expected an array".into()))
                    );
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
                let args = self.args(frame, args);
                frame.pc = next;
                return Ok(Flow::Transfer(Transfer::Call(Box::new(Call::Function {
                    function: *function as usize,
                    args,
                    outs: outs.clone(),
                }))));
            }
            Instr::CallEvent { event, args } => {
                let args = self.args(frame, args);
                frame.pc = next;
                return Ok(Flow::Transfer(Transfer::Call(Box::new(Call::Event {
                    event: *event as usize,
                    args,
                }))));
            }
            Instr::CallNative { name, args, outs } => {
                let values = self.args(frame, args);
                let name = self.name(*name).to_owned();
                let result = self
                    .host
                    .call_native(&name, &values)
                    .map_err(|e| self.error(frame, RuntimeErrorKind::Host(e)))?;
                match (&outs[..], result) {
                    (_, None) | ([], _) => {}
                    ([out], Some(value)) => Self::set(frame, *out, value),
                    (outs, Some(Value::Struct(fields))) => {
                        for (out, (_, value)) in outs.iter().zip(fields.iter()) {
                            Self::set(frame, *out, value.clone());
                        }
                    }
                    (_, Some(other)) => {
                        return Err(self.error(
                            frame,
                            RuntimeErrorKind::Host(format!(
                                "`{name}` has several outputs but answered a {}, not a struct",
                                other.kind_name()
                            )),
                        ));
                    }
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
                        frame.pc = next;
                        return Ok(Flow::Transfer(Transfer::Call(Box::new(Call::Function {
                            function: *index as usize,
                            args: values,
                            outs: Box::new([]),
                        }))));
                    }
                    (true, Some(LocalCall::Event(event))) => {
                        frame.pc = next;
                        return Ok(Flow::Transfer(Transfer::Call(Box::new(Call::Event {
                            event: *event as usize,
                            args: values,
                        }))));
                    }
                    _ => {}
                }
            }
            Instr::Return { values } => {
                return Ok(Flow::Transfer(Transfer::Return(self.args(frame, values))));
            }
            Instr::WaitSeconds { seconds } => {
                let seconds = self.get(frame, *seconds).as_f32().unwrap_or(0.0);
                let resume = if seconds > 0.0 {
                    Resume::At(instance.time + f64::from(seconds))
                } else {
                    Resume::NextTick(instance.ticks)
                };
                return Ok(Flow::Transfer(Transfer::Wait {
                    next,
                    resume,
                    retrigger: false,
                }));
            }
            Instr::WaitSecondsRetrigger { seconds } => {
                let seconds = self.get(frame, *seconds).as_f32().unwrap_or(0.0);
                let resume = if seconds > 0.0 {
                    Resume::At(instance.time + f64::from(seconds))
                } else {
                    Resume::NextTick(instance.ticks)
                };
                return Ok(Flow::Transfer(Transfer::Wait {
                    next,
                    resume,
                    retrigger: true,
                }));
            }
            Instr::WaitTick => {
                let resume = Resume::NextTick(instance.ticks);
                return Ok(Flow::Transfer(Transfer::Wait {
                    next,
                    resume,
                    retrigger: false,
                }));
            }
            Instr::Timer {
                op,
                slot,
                event,
                args,
                dst,
            } => {
                let values = self.args(frame, args);
                let (table, out) = timers::op(
                    *op,
                    &instance.variables[usize::from(*slot)],
                    *event,
                    &values,
                );
                if let Some(table) = table {
                    instance.variables[usize::from(*slot)] = table;
                }
                if let (Some(dst), Some(out)) = (dst, out) {
                    Self::set(frame, *dst, out);
                }
            }
            Instr::Emit { event, args } => {
                let values = self.args(frame, args);
                let name = self.name(*event).to_owned();
                self.host.emit_event(&name, &values).map_err(|e| {
                    self.error(frame, RuntimeErrorKind::Host(format!("{name}: {e}")))
                })?;
            }
            Instr::Bind {
                bind,
                source,
                component,
                event,
                handler,
            } => {
                let source = match self.get(frame, *source) {
                    Value::Entity(bits) => bits,
                    _ => 0,
                };
                let (component, event, handler) = (
                    self.name(*component).to_owned(),
                    self.name(*event).to_owned(),
                    self.name(*handler).to_owned(),
                );
                self.host
                    .bind_event(*bind, source, &component, &event, &handler)
                    .map_err(|e| {
                        self.error(frame, RuntimeErrorKind::Host(format!("{event}: {e}")))
                    })?;
            }
            Instr::WaitFixedTick => {
                let resume = Resume::NextFixedTick(instance.fixed_ticks);
                return Ok(Flow::Transfer(Transfer::Wait {
                    next,
                    resume,
                    retrigger: false,
                }));
            }
            Instr::MultiGate {
                count,
                fired,
                next: order,
                stream,
                random,
                looped,
                start,
                dst,
            } => {
                let state = flow::MultiGate {
                    fired: self.get(frame, Operand::Reg(*fired)).as_u64().unwrap_or(0),
                    next: self.get(frame, Operand::Reg(*order)).as_i32().unwrap_or(-1),
                    stream: self.get(frame, Operand::Reg(*stream)).as_u64().unwrap_or(0),
                };
                let random = self.get(frame, *random).as_bool().unwrap_or(false);
                let looped = self.get(frame, *looped).as_bool().unwrap_or(false);
                let start = self.get(frame, *start).as_i32().unwrap_or(-1);
                let (state, pick) = state.pick(*count, random, looped, start);
                Self::set(frame, *fired, Value::U64(state.fired));
                Self::set(frame, *order, Value::I32(state.next));
                Self::set(frame, *stream, Value::U64(state.stream));
                Self::set(frame, *dst, Value::I32(pick));
            }
            Instr::WaitElapsed { dst } => {
                let elapsed = Value::F32(frame.elapsed);
                Self::set(frame, *dst, elapsed);
            }
            Instr::Math {
                func,
                kind,
                args,
                outs,
            } => {
                // Most operations take a few operands, held on the stack; `string.Format`
                // can take more.
                let mut stack: [Value; 6] = Default::default();
                let heap: Vec<Value>;
                let values: &[Value] = if args.len() <= stack.len() {
                    for (slot, op) in stack.iter_mut().zip(args.iter()) {
                        *slot = self.get(frame, *op);
                    }
                    &stack[..args.len()]
                } else {
                    heap = self.args(frame, args);
                    &heap
                };
                if *func == MathFn::MapFind {
                    // The codegen passes the value type's zero after the map and the key.
                    let (args, zero) = values.split_at(values.len().saturating_sub(1));
                    let zero = zero.first().cloned().unwrap_or_default();
                    let found = collections::find(args, zero)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Math(e)))?;
                    for (out, value) in outs.iter().zip(found) {
                        Self::set(frame, *out, value);
                    }
                } else if let Some(parsed) = strings::parse(*func, values) {
                    let parsed =
                        parsed.map_err(|e| self.error(frame, RuntimeErrorKind::Math(e)))?;
                    for (out, value) in outs.iter().zip(parsed) {
                        Self::set(frame, *out, value);
                    }
                } else if func.is_random() {
                    let (value, state) = mathf::random(*func, values)
                        .map_err(|e| self.error(frame, RuntimeErrorKind::Math(e)))?;
                    if let [out, next] = **outs {
                        Self::set(frame, out, value);
                        Self::set(frame, next, Value::U64(state));
                    }
                } else if *func == MathFn::Break {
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
            Instr::Copy { .. }
            | Instr::LoadVar { .. }
            | Instr::StoreVar { .. }
            | Instr::Jump { .. }
            | Instr::JumpIf { .. }
            | Instr::JumpIfNot { .. }
            | Instr::CallLocal { .. }
            | Instr::Ret => unreachable!("run_frame runs these itself"),
        }
        Ok(Flow::Next(next))
    }

    /// Suspends the frame (which holds no registers) to continue at `next`. An event that
    /// reaches a wait another run of the same event is already suspended at ends there instead
    /// (like Unreal's Delay, a pending wait isn't restarted or doubled).
    fn suspend(
        instance: &mut Instance,
        mut frame: Frame,
        next: u32,
        resume: Resume,
        retrigger: bool,
    ) {
        let waiting_here = instance
            .suspended
            .iter_mut()
            .find(|s| s.frame.body == frame.body && s.frame.pc == next);
        if let Some(waiting) = waiting_here {
            // A retriggerable delay starts over; any other wait ends the new run here.
            if retrigger {
                waiting.resume = resume;
                waiting.since = instance.time;
            }
        } else {
            frame.pc = next;
            instance.suspended.push(Suspended {
                frame,
                resume,
                since: instance.time,
            });
        }
    }
}
