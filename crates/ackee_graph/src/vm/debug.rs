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
//! A run the host waits on for outputs (a function called by the engine or another
//! component) can't stop; nor can a run of an instance that is already paused. Breakpoints
//! and steps reached there are counted in [`Debugger::missed`].

use std::collections::{BTreeSet, VecDeque};

use super::Frame;
use crate::asset::NodeId;
use crate::diagnostic::Section;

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
    breakpoints: BTreeSet<(Section, NodeId)>,
    trace: VecDeque<TraceEntry>,
    pub(super) paused: Option<Vec<Frame>>,
    pub(super) step: Option<Step>,
    missed: u64,
}

impl Debugger {
    /// Adds or removes a breakpoint on a node.
    pub fn set_breakpoint(&mut self, section: Section, node: NodeId, on: bool) {
        if on {
            self.breakpoints.insert((section, node));
        } else {
            self.breakpoints.remove(&(section, node));
        }
    }

    pub fn has_breakpoint(&self, section: &Section, node: NodeId) -> bool {
        self.breakpoints.contains(&(section.clone(), node))
    }

    pub fn breakpoints(&self) -> impl Iterator<Item = &(Section, NodeId)> {
        self.breakpoints.iter()
    }

    pub fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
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

    /// Whether a stop at `section`/`node`, `depth` frames deep, should pause.
    pub(super) fn wants_stop(&self, section: &Section, node: NodeId, depth: usize) -> bool {
        self.step.is_some_and(|step| step.wants(depth)) || self.has_breakpoint(section, node)
    }

    pub(super) fn miss(&mut self) {
        self.missed += 1;
    }
}
