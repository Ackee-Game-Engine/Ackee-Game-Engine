//! State graphs (Phase 87a): the machine a [`GraphKind::StateMachine`](crate::GraphKind) asset
//! (`*.states.ron`) holds, and the interpreter that runs it once a fixed step.
//!
//! What every game otherwise writes as an enum and a `match`: states with functions run on
//! entering, on leaving and on a schedule while in them; transitions on events, on conditions
//! and after a time; and utility scoring that moves between scored states when another one
//! scores clearly better. The functions are the asset's own, compiled to the same bytecode
//! and run on the same VM as a behaviour tree's, and the debugger reads the state and a trace
//! of the changes as it reads a tree's running branch.
//!
//! **One step** of [`StateRunner::tick`], in this order:
//! 1. The first step enters the `entry` state and does nothing else.
//! 2. The time in the state moves on one step.
//! 3. Events queued since the last step, oldest first: each takes the first transition (by
//!    falling priority, then file order) from this state (or from `*`, any other) that is `on`
//!    it and whose condition holds; the others are dropped. One event's change is seen by the
//!    next.
//! 4. If no event changed the state: the first transition without an event whose time has
//!    come (`after`) and whose condition holds.
//! 5. If still nothing changed and the state is scored, on the utility's schedule: every scored
//!    state's score, in file order, and a move to the best (the first of equals) when it beats
//!    this state's score by more than the margin.
//! 6. If still nothing changed: the state's `tick` function, when its schedule (`every`) says.
//!
//! A change runs the old state's `exit`, then the new state's `enter`, and starts its time at
//! zero. Times are whole fixed steps: a schedule of `every` seconds runs every
//! `round(every / step)` steps (at least one), and `after` is reached on the first step where
//! the steps in the state, times the step, reach it. Nothing reads a clock, the runner's state
//! is plain numbers and its trace is in order, so a machine stepped the same with the same
//! answers from its host changes state on the same ticks: what makes a state graph and code
//! written by hand in Rust or C++ give the same report.

use std::collections::{BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::asset::GraphAsset;
use crate::types::PinType;

/// The file name suffix of state graphs.
pub const STATE_GRAPH_EXTENSION: &str = ".states.ron";

/// A transition's `from` that is every state but its `to`.
pub const ANY_STATE: &str = "*";

/// How many changes the runner remembers for the debugger.
pub const TRACE_LENGTH: usize = 256;

/// How far floating-point steps may fall short of an `after` and still reach it.
const CLOCK_SLACK: f64 = 1e-6;

/// The machine of a state graph.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StateGraph {
    /// The state the machine starts in.
    pub entry: String,
    pub states: Vec<GraphState>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<StateTransition>,
    /// Where events come from besides gameplay sending them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<EventBinding>,
    /// Moving between scored states by their scores.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utility: Option<Utility>,
}

impl StateGraph {
    pub fn state(&self, name: &str) -> Option<&GraphState> {
        self.states.iter().find(|s| s.name == name)
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == name)
    }

    /// Transitions by falling priority, equals in file order.
    fn ordered(&self) -> Vec<&StateTransition> {
        let mut transitions: Vec<&StateTransition> = self.transitions.iter().collect();
        transitions.sort_by_key(|t| std::cmp::Reverse(t.priority));
        transitions
    }
}

/// One state and what it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphState {
    pub name: String,
    /// A function of the asset taking and answering nothing, run on entering.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub enter: String,
    /// Run while in the state, on its schedule.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tick: String,
    /// Run on leaving.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub exit: String,
    /// Seconds between ticks; 0 is every step.
    #[serde(skip_serializing_if = "is_zero")]
    pub every: f32,
    /// A function answering a float: how much the state is wanted, for [`Utility`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub score: String,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// A way out of a state.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StateTransition {
    /// A state, or `*` for any state but `to`.
    pub from: String,
    pub to: String,
    /// An event it is taken on; left out, it is checked every step.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub on: String,
    /// A function answering a bool that must hold.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub condition: String,
    /// Seconds in `from` before it can be taken.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<f32>,
    /// Higher is tried first.
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

impl StateTransition {
    fn leaves(&self, state: &str) -> bool {
        self.from == state || (self.from == ANY_STATE && self.to != state)
    }
}

/// An event raised by something other than gameplay sending it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventBinding {
    pub event: String,
    pub source: EventSource,
}

/// What raises a bound event, checked before each step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum EventSource {
    /// A blackboard key that is set (Phase 45b): the event is raised and the key put back to
    /// its zero, so every gameplay language raises it by writing the key.
    Key(String),
    /// An input action pressed this step.
    Action(String),
}

/// How scored states are chosen between.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Utility {
    /// Seconds between scorings.
    pub every: f32,
    /// How much better another state must score to be moved to.
    pub margin: f32,
}

impl Default for Utility {
    fn default() -> Self {
        Self {
            every: 0.5,
            margin: 0.1,
        }
    }
}

/// What a machine asks of the world. The engine runs the asset's functions for the entity;
/// a test answers from a script.
pub trait StateHost {
    /// Runs an `enter`, `tick` or `exit` function.
    fn run(&mut self, function: &str);
    /// Runs a condition. An error answers false.
    fn condition(&mut self, function: &str) -> bool;
    /// Runs a score. An error answers zero.
    fn score(&mut self, function: &str) -> f32;
}

/// Why the state changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChangeReason {
    Entry,
    Event(String),
    Condition,
    /// An `after` with no condition.
    Timer,
    Utility,
}

/// One change, for the debugger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChange {
    /// The machine's tick count.
    pub tick: u64,
    pub from: Option<String>,
    pub to: String,
    pub reason: ChangeReason,
}

/// Runs a machine for one entity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StateRunner {
    current: Option<usize>,
    ticks: u64,
    /// Steps in the current state.
    in_state: u64,
    queue: VecDeque<String>,
    trace: VecDeque<StateChange>,
}

/// Whole steps in `seconds`, at least one.
fn steps(seconds: f32, step: f32) -> u64 {
    if step <= 0.0 {
        return 1;
    }
    ((f64::from(seconds) / f64::from(step)).round() as u64).max(1)
}

impl StateRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// The state it is in, once it has entered one.
    pub fn current<'a>(&self, graph: &'a StateGraph) -> Option<&'a str> {
        self.current
            .and_then(|i| graph.states.get(i))
            .map(|s| s.name.as_str())
    }

    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// Steps spent in the current state.
    pub fn steps_in_state(&self) -> u64 {
        self.in_state
    }

    /// The last [`TRACE_LENGTH`] changes, oldest first.
    pub fn trace(&self) -> impl Iterator<Item = &StateChange> {
        self.trace.iter()
    }

    /// Queues an event for the next step.
    pub fn send(&mut self, event: &str) {
        self.queue.push_back(event.to_owned());
    }

    /// Events waiting for the next step.
    pub fn pending(&self) -> impl Iterator<Item = &str> {
        self.queue.iter().map(String::as_str)
    }

    fn change(
        &mut self,
        graph: &StateGraph,
        host: &mut dyn StateHost,
        to: usize,
        reason: ChangeReason,
    ) {
        let from = self.current.map(|i| graph.states[i].name.clone());
        if let Some(i) = self.current {
            let exit = &graph.states[i].exit;
            if !exit.is_empty() {
                host.run(exit);
            }
        }
        self.current = Some(to);
        self.in_state = 0;
        let state = &graph.states[to];
        if !state.enter.is_empty() {
            host.run(&state.enter);
        }
        if self.trace.len() == TRACE_LENGTH {
            self.trace.pop_front();
        }
        self.trace.push_back(StateChange {
            tick: self.ticks,
            from,
            to: state.name.clone(),
            reason,
        });
    }

    fn holds(host: &mut dyn StateHost, transition: &StateTransition) -> bool {
        transition.condition.is_empty() || host.condition(&transition.condition)
    }

    /// One fixed step of `step` seconds (see the module for the order). The changes it made.
    pub fn tick(&mut self, graph: &StateGraph, host: &mut dyn StateHost, step: f32) -> usize {
        self.ticks += 1;
        let changes_before = self.trace.len();
        let Some(current) = self.current else {
            self.queue.clear();
            if let Some(entry) = graph.index(&graph.entry) {
                self.change(graph, host, entry, ChangeReason::Entry);
            }
            return self.trace.len() - changes_before;
        };
        let _ = current;
        self.in_state += 1;
        let ordered = graph.ordered();
        let mut changed = false;

        // Events.
        while let Some(event) = self.queue.pop_front() {
            let here = graph.states[self.current.expect("entered")].name.clone();
            let elapsed = self.in_state as f64 * f64::from(step);
            let taken = ordered.iter().find(|t| {
                t.on == event
                    && t.leaves(&here)
                    && t.after
                        .is_none_or(|a| elapsed + CLOCK_SLACK >= f64::from(a))
                    && graph.index(&t.to).is_some()
                    && Self::holds(host, t)
            });
            if let Some(transition) = taken {
                let to = graph.index(&transition.to).expect("checked");
                self.change(graph, host, to, ChangeReason::Event(event));
                changed = true;
            }
        }

        // Conditions and timers.
        if !changed {
            let here = graph.states[self.current.expect("entered")].name.clone();
            let elapsed = self.in_state as f64 * f64::from(step);
            let taken = ordered.iter().find(|t| {
                t.on.is_empty()
                    && t.leaves(&here)
                    && t.after
                        .is_none_or(|a| elapsed + CLOCK_SLACK >= f64::from(a))
                    && graph.index(&t.to).is_some()
                    && Self::holds(host, t)
            });
            if let Some(transition) = taken {
                let to = graph.index(&transition.to).expect("checked");
                let reason = if transition.condition.is_empty() {
                    ChangeReason::Timer
                } else {
                    ChangeReason::Condition
                };
                self.change(graph, host, to, reason);
                changed = true;
            }
        }

        // Utility.
        if !changed
            && let Some(utility) = &graph.utility
            && let Some(index) = self.current
            && !graph.states[index].score.is_empty()
            && self.in_state.is_multiple_of(steps(utility.every, step))
        {
            let mut best: Option<(usize, f32)> = None;
            let mut mine = 0.0;
            for (i, state) in graph.states.iter().enumerate() {
                if state.score.is_empty() {
                    continue;
                }
                let score = host.score(&state.score);
                if i == index {
                    mine = score;
                }
                if best.is_none_or(|(_, b)| score > b) {
                    best = Some((i, score));
                }
            }
            if let Some((i, score)) = best
                && i != index
                && score > mine + utility.margin
            {
                self.change(graph, host, i, ChangeReason::Utility);
                changed = true;
            }
        }

        // The state's own tick.
        if !changed && let Some(index) = self.current {
            let state = &graph.states[index];
            if !state.tick.is_empty() && self.in_state.is_multiple_of(steps(state.every, step)) {
                host.run(&state.tick);
            }
        }
        self.trace.len() - changes_before
    }

    /// Puts the machine back to before its first step: the next one enters `entry` again.
    /// Runs nothing.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// What is wrong with a state graph asset, as messages: the machine missing, states named
/// twice or not at all, transitions to states that are not there, and functions that are
/// missing or have the wrong shape.
pub fn check_machine(asset: &GraphAsset) -> Vec<String> {
    let Some(machine) = &asset.machine else {
        return vec!["a state graph needs a `machine`".into()];
    };
    let mut problems = Vec::new();
    let boolean = PinType::parse("bool").expect("bool is a type");
    let floats = [
        PinType::parse("f32").expect("f32 is a type"),
        PinType::parse("f64").expect("f64 is a type"),
    ];
    let function = |name: &str| asset.functions.iter().find(|f| f.name == name);
    let mut names = BTreeSet::new();
    if machine.states.is_empty() {
        problems.push("the machine has no states".into());
    }
    for state in &machine.states {
        let at = format!("state `{}`", state.name);
        if state.name.is_empty() || state.name == ANY_STATE {
            problems.push(format!("{at}: a state needs a name, and `*` is not one"));
        }
        if !names.insert(state.name.as_str()) {
            problems.push(format!("{at}: the name is used twice"));
        }
        if !(state.every.is_finite() && state.every >= 0.0) {
            problems.push(format!("{at}: `every` can't be negative"));
        }
        for (what, name) in [
            ("enter", &state.enter),
            ("tick", &state.tick),
            ("exit", &state.exit),
        ] {
            if name.is_empty() {
                continue;
            }
            match function(name) {
                None => problems.push(format!("{at}: there is no function `{name}`")),
                Some(f) if !f.inputs.is_empty() => problems.push(format!(
                    "{at}: the {what} function `{name}` must take nothing"
                )),
                _ => {}
            }
        }
        if !state.score.is_empty() {
            match function(&state.score) {
                None => problems.push(format!("{at}: there is no function `{}`", state.score)),
                Some(f)
                    if !f.inputs.is_empty()
                        || f.outputs.len() != 1
                        || !floats.contains(&f.outputs[0].ty) =>
                {
                    problems.push(format!(
                        "{at}: the score `{}` must take nothing and answer a float",
                        state.score
                    ));
                }
                _ => {}
            }
        }
    }
    if !names.contains(machine.entry.as_str()) {
        problems.push(format!("the entry `{}` is not a state", machine.entry));
    }
    let mut events = BTreeSet::new();
    for (index, transition) in machine.transitions.iter().enumerate() {
        let at = format!("transition {index}");
        if transition.from != ANY_STATE && !names.contains(transition.from.as_str()) {
            problems.push(format!("{at}: `{}` is not a state", transition.from));
        }
        if !names.contains(transition.to.as_str()) {
            problems.push(format!("{at}: `{}` is not a state", transition.to));
        }
        if transition
            .after
            .is_some_and(|a| !(a.is_finite() && a >= 0.0))
        {
            problems.push(format!("{at}: `after` can't be negative"));
        }
        if !transition.on.is_empty() {
            events.insert(transition.on.as_str());
        }
        if !transition.condition.is_empty() {
            match function(&transition.condition) {
                None => problems.push(format!(
                    "{at}: there is no function `{}`",
                    transition.condition
                )),
                Some(f)
                    if !f.inputs.is_empty()
                        || f.outputs.len() != 1
                        || f.outputs[0].ty != boolean =>
                {
                    problems.push(format!(
                        "{at}: the condition `{}` must take nothing and answer a bool",
                        transition.condition
                    ));
                }
                _ => {}
            }
        }
    }
    for binding in &machine.events {
        if !events.contains(binding.event.as_str()) {
            problems.push(format!(
                "the event `{}` is bound but no transition is on it",
                binding.event
            ));
        }
        let (EventSource::Key(name) | EventSource::Action(name)) = &binding.source;
        if name.is_empty() {
            problems.push(format!("the event `{}` is bound to nothing", binding.event));
        }
    }
    if let Some(utility) = &machine.utility {
        if !(utility.every.is_finite() && utility.every >= 0.0 && utility.margin.is_finite()) {
            problems.push(
                "the utility's `every` and `margin` must be numbers, `every` not negative".into(),
            );
        }
        if machine
            .states
            .iter()
            .filter(|s| !s.score.is_empty())
            .count()
            < 2
        {
            problems.push("utility needs two scored states to choose between".into());
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A host answering from tables and recording what it ran.
    #[derive(Default)]
    struct Script {
        conditions: BTreeMap<String, bool>,
        scores: BTreeMap<String, f32>,
        log: Vec<String>,
    }

    impl StateHost for Script {
        fn run(&mut self, function: &str) {
            self.log.push(function.to_owned());
        }
        fn condition(&mut self, function: &str) -> bool {
            self.conditions.get(function).copied().unwrap_or(false)
        }
        fn score(&mut self, function: &str) -> f32 {
            self.scores.get(function).copied().unwrap_or(0.0)
        }
    }

    const MACHINE: &str = r#"(
        entry: "Idle",
        states: [
            (name: "Idle", enter: "EnterIdle"),
            (name: "Patrol", enter: "EnterPatrol", tick: "Walk", exit: "LeavePatrol", every: 0.25, score: "PatrolScore"),
            (name: "Rest", tick: "Breathe", every: 0.5, score: "RestScore"),
            (name: "Alert", enter: "Shout"),
        ],
        transitions: [
            (from: "Idle", to: "Patrol", after: Some(0.5)),
            (from: "*", to: "Alert", on: "ping", priority: 10),
            (from: "Alert", to: "Rest", condition: "Tired", priority: 1),
            (from: "Alert", to: "Patrol", after: Some(1.0)),
        ],
        events: [(event: "ping", source: Action("Ping"))],
        utility: Some((every: 0.5, margin: 0.25)),
    )"#;

    fn machine() -> StateGraph {
        ron::from_str(MACHINE).unwrap()
    }

    const STEP: f32 = 1.0 / 60.0;

    #[test]
    fn entry_timers_schedules_and_exits_run_in_order() {
        let graph = machine();
        let mut host = Script::default();
        let mut runner = StateRunner::new();
        assert_eq!(runner.tick(&graph, &mut host, STEP), 1);
        assert_eq!(runner.current(&graph), Some("Idle"));
        for _ in 0..29 {
            runner.tick(&graph, &mut host, STEP);
        }
        assert_eq!(
            runner.current(&graph),
            Some("Idle"),
            "29 steps is not half a second"
        );
        runner.tick(&graph, &mut host, STEP);
        assert_eq!(runner.current(&graph), Some("Patrol"));
        for _ in 0..30 {
            runner.tick(&graph, &mut host, STEP);
        }
        let walks = host.log.iter().filter(|l| *l == "Walk").count();
        assert_eq!(walks, 2, "every 15 steps");
        assert_eq!(host.log[..2], ["EnterIdle", "EnterPatrol"]);
        let trace: Vec<(u64, ChangeReason)> =
            runner.trace().map(|c| (c.tick, c.reason.clone())).collect();
        assert_eq!(trace, [(1, ChangeReason::Entry), (31, ChangeReason::Timer)]);
    }

    #[test]
    fn events_take_priority_and_conditions_pick_the_way_out() {
        let graph = machine();
        let mut host = Script::default();
        let mut runner = StateRunner::new();
        runner.tick(&graph, &mut host, STEP);
        runner.send("ping");
        runner.send("unknown");
        runner.tick(&graph, &mut host, STEP);
        assert_eq!(runner.current(&graph), Some("Alert"));
        // Pinged again while alert: `*` is every other state, so nothing changes.
        runner.send("ping");
        runner.tick(&graph, &mut host, STEP);
        assert_eq!(runner.trace().count(), 2);
        host.conditions.insert("Tired".into(), true);
        runner.tick(&graph, &mut host, STEP);
        assert_eq!(runner.current(&graph), Some("Rest"));
        assert_eq!(
            runner.trace().last().unwrap().reason,
            ChangeReason::Condition
        );
        assert!(host.log.contains(&"Shout".to_owned()));
    }

    #[test]
    fn utility_moves_to_a_clearly_better_state_on_its_schedule() {
        let graph = machine();
        let mut host = Script::default();
        host.scores.insert("PatrolScore".into(), 0.9);
        host.scores.insert("RestScore".into(), 0.2);
        let mut runner = StateRunner::new();
        for _ in 0..31 {
            runner.tick(&graph, &mut host, STEP);
        }
        assert_eq!(runner.current(&graph), Some("Patrol"));
        // Better, but not by the margin.
        host.scores.insert("RestScore".into(), 1.1);
        for _ in 0..30 {
            runner.tick(&graph, &mut host, STEP);
        }
        assert_eq!(runner.current(&graph), Some("Patrol"));
        host.scores.insert("RestScore".into(), 1.2);
        for _ in 0..29 {
            runner.tick(&graph, &mut host, STEP);
        }
        assert_eq!(runner.current(&graph), Some("Patrol"), "between scorings");
        runner.tick(&graph, &mut host, STEP);
        assert_eq!(runner.current(&graph), Some("Rest"));
        assert_eq!(runner.trace().last().unwrap().reason, ChangeReason::Utility);
        assert_eq!(host.log.last().map(String::as_str), Some("LeavePatrol"));
    }

    #[test]
    fn the_same_steps_change_state_on_the_same_ticks() {
        let run = || {
            let graph = machine();
            let mut host = Script::default();
            let mut runner = StateRunner::new();
            for tick in 0..600u32 {
                host.scores
                    .insert("PatrolScore".into(), ((tick / 90) % 2) as f32);
                host.scores
                    .insert("RestScore".into(), (((tick / 90) + 1) % 2) as f32);
                if tick % 137 == 50 {
                    runner.send("ping");
                }
                runner.tick(&graph, &mut host, STEP);
            }
            (runner.trace().cloned().collect::<Vec<_>>(), host.log)
        };
        let (trace, log) = run();
        assert!(trace.len() > 6, "{trace:?}");
        assert_eq!((trace, log), run());
    }

    #[test]
    fn machines_are_checked_and_round_trip() {
        let graph = machine();
        let back: StateGraph = ron::from_str(&ron::to_string(&graph).unwrap()).unwrap();
        assert_eq!(back, graph);
        // And through the asset's canonical text, as the editor and the tools save it.
        let asset = GraphAsset {
            version: crate::GRAPH_VERSION,
            kind: crate::GraphKind::StateMachine,
            machine: Some(graph.clone()),
            ..GraphAsset::default()
        };
        let text = asset.to_ron();
        let read = GraphAsset::parse(&text, std::path::Path::new("a.states.ron")).unwrap();
        assert_eq!(read.machine.as_ref(), Some(&graph), "{text}");
        assert_eq!(read.to_ron(), text);
        let asset = GraphAsset {
            kind: crate::GraphKind::StateMachine,
            machine: Some(StateGraph {
                entry: "Nowhere".into(),
                states: vec![GraphState {
                    name: "A".into(),
                    enter: "Missing".into(),
                    ..GraphState::default()
                }],
                transitions: vec![StateTransition {
                    from: "A".into(),
                    to: "B".into(),
                    ..StateTransition::default()
                }],
                events: vec![EventBinding {
                    event: "unheard".into(),
                    source: EventSource::Key("k".into()),
                }],
                utility: Some(Utility::default()),
            }),
            ..GraphAsset::default()
        };
        let problems = check_machine(&asset);
        for wanted in [
            "the entry `Nowhere` is not a state",
            "there is no function `Missing`",
            "`B` is not a state",
            "no transition is on it",
            "two scored states",
        ] {
            assert!(
                problems.iter().any(|p| p.contains(wanted)),
                "{wanted}: {problems:?}"
            );
        }
    }
}
