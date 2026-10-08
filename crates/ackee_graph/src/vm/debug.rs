//! Debugging a graph instance: breakpoints, stepping, the paused call stack, pin values and
//! the recent execution path.
//!
//! Debugging is per [`Instance`](super::Instance) and off until
//! [`Instance::debugger_mut`](super::Instance::debugger_mut) turns it on. A debugged instance
//! records every node whose code starts (an impure node, before its pure inputs are
//! evaluated) in a trace, and stops there when the node has a breakpoint or a step asks for
//! it. Stopping suspends the run: every frame of the graph's own call stack (events, custom
//! events and functions it called) is kept, the event graphs' registers go back to the
//! instance, and the run returns to whoever started it. [`resume`](super::resume) continues
//! it, running until the next stop the mode asks for or the end.
//!
//! A run the host waits on for outputs (a function called by the engine, or by C++ or Rust)
//! can't return to the host half done. It stops through a [`BreakHandler`] instead, when the
//! debugger has one: the handler is called there and then with a [`SyncStop`] (where it is,
//! its pin values and the variables) and answers how to go on, so stepping into a graph
//! function called from a module works like any other. Without a handler, and in a run of an
//! instance that is already paused, breakpoints and steps reached are counted in
//! [`Debugger::missed`].
//!
//! Phase 38d: a breakpoint may have a [`Condition`] (an expression over pins and variables,
//! computed with the VM's own maths) and a [`HitCount`]; a data breakpoint stops right after
//! the graph writes a variable (reading it doesn't); and with profiling on, each node's time
//! is added up (from its start to the next node's, so a node's pure inputs count as its own).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

pub use super::condition::{Condition, Scope};
use super::{Frame, Value};
use crate::asset::NodeId;
use crate::diagnostic::Section;

/// Which hits of a breakpoint stop (hits are counted only while its condition holds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitCount {
    /// Only the `n`th.
    Equals(u64),
    /// The `n`th and every one after.
    AtLeast(u64),
    /// Every `n`th.
    MultipleOf(u64),
}

impl HitCount {
    pub fn stops(self, hits: u64) -> bool {
        match self {
            Self::Equals(n) => hits == n,
            Self::AtLeast(n) => hits >= n,
            Self::MultipleOf(n) => n != 0 && hits.is_multiple_of(n),
        }
    }
}

/// A breakpoint on a node.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Breakpoint {
    pub condition: Option<Condition>,
    pub hit_count: Option<HitCount>,
    /// Times it was reached with its condition holding.
    pub hits: u64,
}

impl Breakpoint {
    pub fn when(condition: &str) -> Result<Self, String> {
        Ok(Self {
            condition: Some(Condition::parse(condition)?),
            ..Self::default()
        })
    }
}

/// Why a run stopped.
#[derive(Debug, Clone, PartialEq)]
pub enum StopReason {
    Breakpoint,
    Step,
    /// The graph wrote a variable with a data breakpoint.
    Write {
        variable: String,
        old: Value,
        new: Value,
    },
    /// A breakpoint's condition couldn't be computed; the run stops so it can be fixed.
    ConditionError(String),
}

/// A stop in a run the host waits on, as its [`BreakHandler`] sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncStop {
    pub section: Section,
    pub node: NodeId,
    pub reason: StopReason,
    /// How many of the graph's own frames the run has (1 in the function the host called).
    pub depth: usize,
    /// The value outputs of the function or event graph it is in, by node and pin.
    pub pins: Vec<(NodeId, String, Value)>,
    /// The graph's variables, by name.
    pub variables: Vec<(String, Value)>,
}

/// Called where a run the host waits on stops; answers how it goes on.
#[derive(Clone)]
pub struct BreakHandler(pub Arc<dyn Fn(&SyncStop) -> StepMode + Send + Sync>);

impl std::fmt::Debug for BreakHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BreakHandler")
    }
}

/// A node's time, with profiling on.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NodeTime {
    /// Times it started.
    pub runs: u64,
    pub seconds: f64,
}

/// How many recently started nodes the trace keeps.
pub const TRACE_LENGTH: usize = 512;

/// How a paused run continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepMode {
    /// Until the next breakpoint.
    Continue,
    /// To the next node in this function or event, or a caller.
    Over,
    /// To the next node, entering calls.
    Into,
    /// To the next node in a caller.
    Out,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Step {
    pub(super) mode: StepMode,
    /// The call depth the step started at.
    pub(super) depth: usize,
}

impl Step {
    pub(super) fn wants(self, depth: usize) -> bool {
        match self.mode {
            StepMode::Continue => false,
            StepMode::Into => true,
            StepMode::Over => depth <= self.depth,
            StepMode::Out => depth < self.depth,
        }
    }
}

/// A node that started running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceEntry {
    /// The instance's tick count when it ran.
    pub tick: u64,
    pub section: Section,
    pub node: NodeId,
}

/// One frame of a paused run: where it is (the stopped node for the innermost frame, the
/// calling node for the others).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackEntry {
    pub section: Section,
    pub node: NodeId,
}

/// An instance's debugging state.
#[derive(Debug, Clone, Default)]
pub struct Debugger {
    breakpoints: BTreeMap<(Section, NodeId), Breakpoint>,
    /// Variables whose writes stop the run, by slot.
    data_breakpoints: BTreeSet<usize>,
    trace: VecDeque<TraceEntry>,
    pub(super) paused: Option<Vec<Frame>>,
    pub(super) step: Option<Step>,
    missed: u64,
    /// Why the paused run stopped.
    pub(super) reason: Option<StopReason>,
    pub(super) handler: Option<BreakHandler>,
    /// Stops a [`BreakHandler`] took.
    synced: u64,
    profiling: bool,
    /// The node timed since the clock reading, with profiling on.
    pub(super) timing: Option<(Section, NodeId, web_time::Instant)>,
    times: BTreeMap<(Section, NodeId), NodeTime>,
}

impl Debugger {
    /// Adds or removes a breakpoint on a node (one without a condition or hit count).
    pub fn set_breakpoint(&mut self, section: Section, node: NodeId, on: bool) {
        if on {
            self.breakpoints.entry((section, node)).or_default();
        } else {
            self.breakpoints.remove(&(section, node));
        }
    }

    /// Adds a breakpoint with a condition or hit count, replacing the node's breakpoint; one
    /// with the same condition and hit count keeps its hits.
    pub fn set_breakpoint_with(&mut self, section: Section, node: NodeId, breakpoint: Breakpoint) {
        match self.breakpoints.get(&(section.clone(), node)) {
            Some(old)
                if old.condition == breakpoint.condition
                    && old.hit_count == breakpoint.hit_count => {}
            _ => {
                self.breakpoints.insert((section, node), breakpoint);
            }
        }
    }

    pub fn breakpoint(&self, section: &Section, node: NodeId) -> Option<&Breakpoint> {
        self.breakpoints.get(&(section.clone(), node))
    }

    pub fn has_breakpoint(&self, section: &Section, node: NodeId) -> bool {
        self.breakpoints.contains_key(&(section.clone(), node))
    }

    pub fn breakpoints(&self) -> impl Iterator<Item = &(Section, NodeId)> {
        self.breakpoints.keys()
    }

    pub fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
        self.data_breakpoints.clear();
    }

    /// Stops the run right after the graph writes variable `slot` (in the graph's variable
    /// order; [`crate::vm::variable_slot`] finds it by name).
    pub fn set_data_breakpoint(&mut self, slot: usize, on: bool) {
        if on {
            self.data_breakpoints.insert(slot);
        } else {
            self.data_breakpoints.remove(&slot);
        }
    }

    pub fn data_breakpoints(&self) -> impl Iterator<Item = usize> + '_ {
        self.data_breakpoints.iter().copied()
    }

    #[inline]
    pub(super) fn watches_writes(&self) -> bool {
        !self.data_breakpoints.is_empty()
    }

    pub(super) fn has_data_breakpoint(&self, slot: usize) -> bool {
        self.data_breakpoints.contains(&slot)
    }

    /// Why the paused run stopped.
    pub fn stop_reason(&self) -> Option<&StopReason> {
        self.reason.as_ref()
    }

    /// Lets runs the host waits on stop: `handler` is called at each stop and answers how to
    /// go on.
    pub fn set_break_handler(&mut self, handler: Option<BreakHandler>) {
        self.handler = handler;
    }

    pub fn break_handler(&self) -> Option<&BreakHandler> {
        self.handler.as_ref()
    }

    /// Stops a break handler took.
    pub fn synced(&self) -> u64 {
        self.synced
    }

    pub(super) fn sync(&mut self) {
        self.synced += 1;
    }

    /// Adds up each node's time while on; turning it on starts the counts over.
    pub fn set_profiling(&mut self, on: bool) {
        if on && !self.profiling {
            self.times.clear();
        }
        self.profiling = on;
        self.timing = None;
    }

    pub fn is_profiling(&self) -> bool {
        self.profiling
    }

    /// Each node's runs and time since profiling started.
    pub fn node_times(&self) -> &BTreeMap<(Section, NodeId), NodeTime> {
        &self.times
    }

    /// The node about to run starts the clock; the one timed before stops it.
    pub(super) fn time(&mut self, next: Option<(&Section, NodeId)>) {
        if !self.profiling {
            return;
        }
        let now = web_time::Instant::now();
        if let Some((section, node, since)) = self.timing.take() {
            let entry = self.times.entry((section, node)).or_default();
            entry.runs += 1;
            entry.seconds += now.duration_since(since).as_secs_f64();
        }
        self.timing = next.map(|(section, node)| (section.clone(), node, now));
    }

    /// Counts a hit of the node's breakpoint (its condition already holds) and answers
    /// whether it stops.
    pub(super) fn hit(&mut self, section: &Section, node: NodeId) -> bool {
        let Some(breakpoint) = self.breakpoints.get_mut(&(section.clone(), node)) else {
            return false;
        };
        breakpoint.hits += 1;
        breakpoint
            .hit_count
            .is_none_or(|count| count.stops(breakpoint.hits))
    }

    /// Whether a run is paused, waiting for [`resume`](super::resume).
    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    /// Recently started nodes, oldest first.
    pub fn trace(&self) -> impl Iterator<Item = &TraceEntry> {
        self.trace.iter()
    }

    pub fn clear_trace(&mut self) {
        self.trace.clear();
    }

    /// Breakpoints and steps reached where the run couldn't stop.
    pub fn missed(&self) -> u64 {
        self.missed
    }

    pub(super) fn record(&mut self, tick: u64, section: &Section, node: NodeId) {
        if self.trace.len() == TRACE_LENGTH {
            self.trace.pop_front();
        }
        self.trace.push_back(TraceEntry {
            tick,
            section: section.clone(),
            node,
        });
    }

    /// Whether a step stops at a node `depth` frames deep.
    pub(super) fn step_wants(&self, depth: usize) -> bool {
        self.step.is_some_and(|step| step.wants(depth))
    }

    /// Steps from a stop the host waited through, `depth` frames deep.
    pub(super) fn step_from(&mut self, mode: StepMode, depth: usize) {
        self.step = (mode != StepMode::Continue).then_some(Step { mode, depth });
    }

    pub(super) fn miss(&mut self) {
        self.missed += 1;
    }
}
