//! Behaviour trees (Phase 45a): the tree a [`GraphKind::Behaviour`](crate::GraphKind) asset
//! holds, and the interpreter that runs it once a fixed step.
//!
//! A tree is composites (selector, sequence, parallel) over tasks, each node with decorators
//! that gate it (conditions, blackboard-key observers, cooldowns), repeat it (loop) or bound it
//! (time limit). A task is a function of the asset, a wait, a latent engine function (36c:
//! `move_to`, `play_montage`, ...) or an external task gameplay code finishes.
//!
//! The interpreter, [`TreeRunner`], keeps each node's state by its [`NodeId`] and reaches the
//! world only through a [`TreeHost`], so it is the same in the engine and in a test. It reads
//! no clock but the step it is ticked with, keeps its state in ordered maps and walks children
//! in file order, so a tree ticked the same steps with the same answers from its host runs the
//! same branches on the same ticks.
//!
//! **Services** (Phase 87f) are a node's background work: a function of the asset run when the
//! node is entered and then every so many seconds while it runs (updating a target, a
//! distance or a flag in the blackboard), in file order before the node's own work. They stop
//! when the node does.
//!
//! **Aborts.** An observer whose `aborts` includes its own node ends that node while it runs,
//! once its condition stops holding. One whose `aborts` includes lower branches, on a child of
//! a selector, ends the running branch of lower priority once its condition holds, and the
//! selector restarts from the observer's child. An aborted task is told so
//! ([`TreeHost::abort`]) and its node's `completed` function is not run: that function is for
//! a task that finished.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use ackee_gameplay::tags::TagQuery;

use crate::asset::{GraphAsset, NodeId};
use crate::types::PinType;

/// The file name suffix of behaviour graphs. Like animation graphs, they are assets the engine
/// runs for an agent, not module components, so they are deliberately not `*.graph.ron`.
pub const BEHAVIOUR_GRAPH_EXTENSION: &str = ".behaviour.ron";

/// One node of a tree: what it is, what gates it and its children.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TreeNode {
    /// Unique within the tree; the debugger and the runner's state hold it.
    pub id: NodeId,
    /// What the editor and the debugger show; the kind's name without one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub kind: TreeNodeKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decorators: Vec<Decorator>,
    /// Composites only, in priority order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<TreeNode>,
    /// A function of the asset taking one `bool` (whether the node succeeded), run when the
    /// node finishes on its own. It is not run when the node is aborted.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub completed: String,
}

impl TreeNode {
    pub fn new(id: u32, kind: TreeNodeKind) -> Self {
        Self {
            id: NodeId(id),
            name: String::new(),
            kind,
            decorators: Vec::new(),
            children: Vec::new(),
            completed: String::new(),
        }
    }

    pub fn with_children(mut self, children: Vec<TreeNode>) -> Self {
        self.children = children;
        self
    }

    pub fn with_decorator(mut self, decorator: Decorator) -> Self {
        self.decorators.push(decorator);
        self
    }

    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// What the debugger shows for the node.
    pub fn label(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match &self.kind {
            TreeNodeKind::Selector => "Selector".into(),
            TreeNodeKind::Sequence => "Sequence".into(),
            TreeNodeKind::Parallel(_) => "Parallel".into(),
            TreeNodeKind::Task(Task::Function(f)) => f.clone(),
            TreeNodeKind::Task(Task::Wait(s)) => format!("Wait {s}s"),
            TreeNodeKind::Task(Task::Latent { function, .. }) => function.clone(),
            TreeNodeKind::Task(Task::External(name)) => name.clone(),
            TreeNodeKind::Task(Task::Ability(path)) => path
                .rsplit('/')
                .next()
                .unwrap_or(path)
                .trim_end_matches(".ability.ron")
                .to_owned(),
        }
    }

    /// This node and every node under it, depth first in file order.
    pub fn walk(&self) -> Vec<&TreeNode> {
        let mut out = vec![self];
        for child in &self.children {
            out.extend(child.walk());
        }
        out
    }

    /// The node with this id, here or under here.
    pub fn find(&self, id: NodeId) -> Option<&TreeNode> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(id))
    }

    fn task(&self) -> Option<&Task> {
        match &self.kind {
            TreeNodeKind::Task(task) => Some(task),
            _ => None,
        }
    }
}

/// What a node does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeNodeKind {
    /// Runs its children in order until one succeeds; fails if none does.
    Selector,
    /// Runs its children in order until one fails; succeeds if none does.
    Sequence,
    /// Runs every child at once, each tick, finishing as the policy says.
    Parallel(ParallelPolicy),
    Task(Task),
}

/// When a parallel finishes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParallelPolicy {
    /// Succeeds once every child has; fails as soon as one fails.
    #[default]
    All,
    /// Succeeds as soon as one child does; fails once every child has.
    Any,
}

/// What a leaf does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Task {
    /// A function of the asset taking nothing and answering a `bool` (whether it succeeded),
    /// or nothing (it succeeded). It finishes the tick it starts.
    Function(String),
    /// Succeeds once this many seconds of fixed steps have passed.
    Wait(f32),
    /// A latent engine function (Phase 36c), started with these arguments by parameter name
    /// (left out, a parameter gets its type's zero, which for an entity is the agent itself),
    /// then polled once a step until it is done.
    Latent {
        function: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        args: BTreeMap<String, TaskArg>,
    },
    /// A task gameplay code runs: C++, Rust or a graph component sees it running by name and
    /// finishes it, succeeded or failed.
    External(String),
    /// An ability of the agent's (Phase 87b), by its `*.ability.ron`: activated when the task
    /// starts, running until the activation ends (succeeded when every task of the ability
    /// ran), cancelled when the tree aborts it. One that will not activate fails at once.
    Ability(String),
}

/// An argument of a latent task.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskArg {
    /// A constant.
    Value(crate::PropertyLiteral),
    /// The value of a blackboard key when the task starts.
    Key(String),
}

/// Something that gates, repeats or bounds a node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decorator {
    /// A function of the asset taking nothing and answering a `bool`: the node is entered only
    /// when it answers true (false, with `invert`).
    Condition {
        function: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        invert: bool,
    },
    /// The node is not entered again until this many seconds after it last ended.
    Cooldown(f32),
    /// The node runs again when it succeeds, this many times in all (0 is for ever). Each
    /// repeat starts on the next step.
    Loop(u32),
    /// The node is aborted and fails once it has run this many seconds.
    TimeLimit(f32),
    /// A blackboard key: the node is entered only while the condition holds, and `aborts` says
    /// what a change ends.
    Observer {
        key: String,
        #[serde(default, skip_serializing_if = "KeyCondition::is_set")]
        condition: KeyCondition,
        #[serde(default, skip_serializing_if = "Aborts::is_none")]
        aborts: Aborts,
    },
    /// A service (Phase 87f): a function of the asset taking and answering nothing, run when the
    /// node is entered and every `every` seconds of fixed steps while it runs.
    Service { function: String, every: f32 },
    /// Gameplay tags (Phase 54a): the node is entered only while the tags of the agent, or of
    /// the entity a blackboard key holds, match `query`, written as the SDKs write a
    /// [`TagQuery`]: `"Status.Burning, ?Team.Red, ?Team.Blue, !Status.Dead"` (each tag
    /// required, `?` one of several, `!` absent; a parent matches what is under it). `aborts`
    /// works as an observer's: `own` ends the node once the tags stop matching, `lower` ends a
    /// lower branch under a selector once they match.
    Tags {
        #[serde(default, skip_serializing_if = "TagSubject::is_agent")]
        of: TagSubject,
        query: String,
        #[serde(default, skip_serializing_if = "Aborts::is_none")]
        aborts: Aborts,
    },
}

/// Whose tags a [`Decorator::Tags`] reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TagSubject {
    /// The agent running the tree.
    #[default]
    Agent,
    /// The entity a blackboard key holds (a target). With no entity there, nothing matches.
    Key(String),
}

impl TagSubject {
    fn is_agent(&self) -> bool {
        *self == Self::Agent
    }
}

/// What an observer asks of its key. A key is set when it holds something other than its
/// type's zero: true, a number other than 0, an entity, a name or a vector other than zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyCondition {
    #[default]
    IsSet,
    IsNotSet,
}

impl KeyCondition {
    fn is_set(&self) -> bool {
        *self == Self::IsSet
    }
}

/// What an observer's change ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aborts {
    /// Nothing: the condition is only checked when the node is entered.
    #[default]
    None,
    /// Its own node, while it runs, once the condition stops holding.
    Own,
    /// The running branches after it under a selector, once the condition holds.
    Lower,
    Both,
}

impl Aborts {
    fn is_none(&self) -> bool {
        *self == Self::None
    }

    fn own(self) -> bool {
        matches!(self, Self::Own | Self::Both)
    }

    fn lower(self) -> bool {
        matches!(self, Self::Lower | Self::Both)
    }
}

/// How a node is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Running,
    Succeeded,
    Failed,
}

impl Status {
    pub fn finished(ok: bool) -> Self {
        if ok { Self::Succeeded } else { Self::Failed }
    }
}

/// What a tree asks of the world. The engine answers from the agent's blackboard, the graph
/// VM and the latent engine functions; a test answers from a script.
pub trait TreeHost {
    /// Runs a condition function of the asset. An error answers false.
    fn condition(&mut self, function: &str) -> bool;

    /// Whether a blackboard key holds something other than its type's zero.
    fn key_set(&mut self, key: &str) -> bool;

    /// Whether the gameplay tags of the agent, or of the entity a key holds, match a query
    /// (Phase 54a). With no entity to read, false.
    fn tags_match(&mut self, of: &TagSubject, query: &TagQuery) -> bool;

    /// Starts a task (never a [`Task::Wait`], which the runner counts itself).
    fn start(&mut self, node: NodeId, task: &Task) -> Status;

    /// Polls a task [`TreeHost::start`] answered running.
    fn poll(&mut self, node: NodeId, task: &Task) -> Status;

    /// Ends a running task early. Its completion is not run.
    fn abort(&mut self, node: NodeId, task: &Task);

    /// Runs a node's `completed` function.
    fn completed(&mut self, node: NodeId, function: &str, succeeded: bool);

    /// Runs a service's function (Phase 87f).
    fn service(&mut self, node: NodeId, function: &str);
}

/// What the runner remembers of one node.
#[derive(Debug, Clone, Default, PartialEq)]
struct NodeState {
    running: bool,
    /// Sequences and selectors: the child running or next to run.
    child: usize,
    /// Parallels: each child's result once it has one.
    results: Vec<Option<bool>>,
    /// When it was entered, in seconds of the runner's clock.
    started: f64,
    /// Repeats done under a `loop`.
    loops: u32,
    /// A task under a `loop` starts again on its next tick.
    restart: bool,
    /// When a `cooldown` lets it be entered again.
    ready_at: f64,
    /// When each of its services (in decorator order) runs next.
    services: Vec<f64>,
}

/// How far floating-point steps may fall short of a wait or a limit and still reach it.
const CLOCK_SLACK: f64 = 1e-6;

/// Runs a tree for one agent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TreeRunner {
    states: BTreeMap<NodeId, NodeState>,
    time: f64,
    ticks: u64,
    last: Option<bool>,
}

impl TreeRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seconds of fixed steps the tree has been ticked.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// How many times the tree has been ticked.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    /// How the whole tree last finished; `None` while it has not.
    pub fn last_result(&self) -> Option<bool> {
        self.last
    }

    /// Runs the tree for one fixed step of `step` seconds. A root that finishes is entered
    /// again on the next tick.
    pub fn tick(&mut self, tree: &TreeNode, host: &mut dyn TreeHost, step: f32) -> Status {
        self.time += f64::from(step);
        self.ticks += 1;
        let status = self.run(tree, host);
        if status != Status::Running {
            self.last = Some(status == Status::Succeeded);
        }
        status
    }

    /// Ends whatever runs, as an abort: tasks are told, completions are not run.
    pub fn stop(&mut self, tree: &TreeNode, host: &mut dyn TreeHost) {
        self.abort(tree, host);
    }

    /// Whether the node is running.
    pub fn is_running(&self, node: NodeId) -> bool {
        self.states.get(&node).is_some_and(|s| s.running)
    }

    /// The running branch: every running node, depth first in file order. This is what the
    /// debugger highlights.
    pub fn running_branch(&self, tree: &TreeNode) -> Vec<NodeId> {
        tree.walk()
            .into_iter()
            .filter(|n| self.is_running(n.id))
            .map(|n| n.id)
            .collect()
    }

    fn state(&mut self, id: NodeId) -> &mut NodeState {
        self.states.entry(id).or_default()
    }

    fn run(&mut self, node: &TreeNode, host: &mut dyn TreeHost) -> Status {
        let entering = !self.is_running(node.id);
        if entering {
            if !self.gates_pass(node, host) {
                return Status::Failed;
            }
            let time = self.time;
            let children = node.children.len();
            let state = self.state(node.id);
            state.running = true;
            state.child = 0;
            state.results = vec![None; children];
            state.started = time;
            state.restart = false;
            state.services.clear();
            self.run_services(node, host, true);
        } else {
            // Observers on the node itself, then its time limit.
            for decorator in &node.decorators {
                let ends = match decorator {
                    Decorator::Observer {
                        key,
                        condition,
                        aborts,
                    } => aborts.own() && !observed(host, key, *condition),
                    Decorator::Tags { of, query, aborts } => {
                        aborts.own() && !tagged(host, of, query)
                    }
                    Decorator::TimeLimit(limit) => {
                        let started = self.state(node.id).started;
                        self.time - started + CLOCK_SLACK >= f64::from(*limit)
                    }
                    _ => false,
                };
                if ends {
                    self.abort(node, host);
                    return Status::Failed;
                }
            }
            self.run_services(node, host, false);
        }
        let status = match &node.kind {
            TreeNodeKind::Task(task) => self.run_task(node, task, entering, host),
            TreeNodeKind::Sequence => self.run_sequence(node, host),
            TreeNodeKind::Selector => self.run_selector(node, entering, host),
            TreeNodeKind::Parallel(policy) => self.run_parallel(node, *policy, host),
        };
        if status == Status::Running {
            return status;
        }
        self.finish(node, status, host)
    }

    fn run_task(
        &mut self,
        node: &TreeNode,
        task: &Task,
        entering: bool,
        host: &mut dyn TreeHost,
    ) -> Status {
        let state = self.state(node.id);
        let starting = entering || std::mem::take(&mut state.restart);
        match task {
            Task::Wait(seconds) => {
                if starting {
                    self.state(node.id).started = self.time;
                }
                let started = self.state(node.id).started;
                if self.time - started + CLOCK_SLACK >= f64::from(*seconds) {
                    Status::Succeeded
                } else {
                    Status::Running
                }
            }
            _ if starting => host.start(node.id, task),
            _ => host.poll(node.id, task),
        }
    }

    fn run_sequence(&mut self, node: &TreeNode, host: &mut dyn TreeHost) -> Status {
        loop {
            let index = self.state(node.id).child;
            let Some(child) = node.children.get(index) else {
                return Status::Succeeded;
            };
            match self.run(child, host) {
                Status::Running => return Status::Running,
                Status::Failed => return Status::Failed,
                Status::Succeeded => self.state(node.id).child += 1,
            }
        }
    }

    fn run_selector(&mut self, node: &TreeNode, entering: bool, host: &mut dyn TreeHost) -> Status {
        if !entering {
            // A higher-priority child whose observer now lets it in takes over.
            let running = self.state(node.id).child;
            let preempting = node.children[..running.min(node.children.len())]
                .iter()
                .position(|child| {
                    child.decorators.iter().any(|d| {
                        matches!(
                            d,
                            Decorator::Observer { aborts, .. } | Decorator::Tags { aborts, .. }
                                if aborts.lower()
                        )
                    }) && self.gates_pass(child, host)
                });
            if let Some(index) = preempting {
                if let Some(child) = node.children.get(running) {
                    self.abort(child, host);
                }
                self.state(node.id).child = index;
            }
        }
        loop {
            let index = self.state(node.id).child;
            let Some(child) = node.children.get(index) else {
                return Status::Failed;
            };
            match self.run(child, host) {
                Status::Running => return Status::Running,
                Status::Succeeded => return Status::Succeeded,
                Status::Failed => self.state(node.id).child += 1,
            }
        }
    }

    fn run_parallel(
        &mut self,
        node: &TreeNode,
        policy: ParallelPolicy,
        host: &mut dyn TreeHost,
    ) -> Status {
        for (index, child) in node.children.iter().enumerate() {
            if self.state(node.id).results[index].is_some() {
                continue;
            }
            let status = self.run(child, host);
            if status != Status::Running {
                self.state(node.id).results[index] = Some(status == Status::Succeeded);
            }
        }
        let results = self.state(node.id).results.clone();
        let decided = match policy {
            ParallelPolicy::All if results.contains(&Some(false)) => Some(Status::Failed),
            ParallelPolicy::All if results.iter().all(|r| *r == Some(true)) => {
                Some(Status::Succeeded)
            }
            ParallelPolicy::Any if results.contains(&Some(true)) => Some(Status::Succeeded),
            ParallelPolicy::Any if results.iter().all(|r| *r == Some(false)) => {
                Some(Status::Failed)
            }
            _ => None,
        };
        match decided {
            Some(status) => {
                for child in &node.children {
                    self.abort(child, host);
                }
                status
            }
            None => Status::Running,
        }
    }

    /// A node finished on its own: its completion runs, then its cooldown starts or its loop
    /// goes round again.
    fn finish(&mut self, node: &TreeNode, status: Status, host: &mut dyn TreeHost) -> Status {
        let succeeded = status == Status::Succeeded;
        let time = self.time;
        let state = self.state(node.id);
        state.running = false;
        if !node.completed.is_empty() {
            host.completed(node.id, &node.completed, succeeded);
        }
        for decorator in &node.decorators {
            match decorator {
                Decorator::Cooldown(seconds) => {
                    self.state(node.id).ready_at = time + f64::from(*seconds);
                }
                Decorator::Loop(count) if succeeded => {
                    let children = node.children.len();
                    let state = self.state(node.id);
                    if *count == 0 || state.loops + 1 < *count {
                        state.loops += 1;
                        state.running = true;
                        state.child = 0;
                        state.results = vec![None; children];
                        state.restart = true;
                        return Status::Running;
                    }
                }
                _ => {}
            }
        }
        self.state(node.id).loops = 0;
        status
    }

    /// Runs a node's services that are due: all of them as it is entered, then each when its
    /// time comes, in decorator order.
    fn run_services(&mut self, node: &TreeNode, host: &mut dyn TreeHost, entering: bool) {
        let time = self.time;
        let mut index = 0;
        for decorator in &node.decorators {
            let Decorator::Service { function, every } = decorator else {
                continue;
            };
            let every = f64::from(every.max(0.0));
            let state = self.state(node.id);
            if entering || state.services.len() <= index {
                state.services.push(time + every);
                host.service(node.id, function);
            } else if time + CLOCK_SLACK >= state.services[index] {
                state.services[index] += every.max(f64::EPSILON);
                host.service(node.id, function);
            }
            index += 1;
        }
    }

    /// Ends a node and everything running under it. Tasks are told; completions are not run.
    fn abort(&mut self, node: &TreeNode, host: &mut dyn TreeHost) {
        if !self.is_running(node.id) {
            return;
        }
        for child in &node.children {
            self.abort(child, host);
        }
        if let Some(task) = node.task()
            && !matches!(task, Task::Wait(_))
        {
            host.abort(node.id, task);
        }
        let time = self.time;
        let cooldown = node.decorators.iter().find_map(|d| match d {
            Decorator::Cooldown(seconds) => Some(*seconds),
            _ => None,
        });
        let state = self.state(node.id);
        state.running = false;
        state.loops = 0;
        state.restart = false;
        if let Some(seconds) = cooldown {
            state.ready_at = time + f64::from(seconds);
        }
    }

    /// Whether the node may be entered: its conditions and observers hold and no cooldown
    /// is counting down, checked in file order.
    fn gates_pass(&mut self, node: &TreeNode, host: &mut dyn TreeHost) -> bool {
        for decorator in &node.decorators {
            let pass = match decorator {
                Decorator::Condition { function, invert } => host.condition(function) != *invert,
                Decorator::Observer { key, condition, .. } => observed(host, key, *condition),
                Decorator::Tags { of, query, .. } => tagged(host, of, query),
                Decorator::Cooldown(_) => {
                    let ready = self.states.get(&node.id).map_or(0.0, |s| s.ready_at);
                    self.time + CLOCK_SLACK >= ready
                }
                Decorator::Loop(_) | Decorator::TimeLimit(_) | Decorator::Service { .. } => true,
            };
            if !pass {
                return false;
            }
        }
        true
    }
}

fn observed(host: &mut dyn TreeHost, key: &str, condition: KeyCondition) -> bool {
    host.key_set(key) == (condition == KeyCondition::IsSet)
}

fn tagged(host: &mut dyn TreeHost, of: &TagSubject, query: &str) -> bool {
    host.tags_match(of, &TagQuery::parse(query))
}

/// What is wrong with a behaviour asset's tree, as messages: duplicate ids, composites
/// without children or tasks with them, and functions that are missing or have the wrong
/// shape. The asset's own functions are checked; latent functions are the engine's to check.
pub fn check_tree(asset: &GraphAsset) -> Vec<String> {
    let Some(tree) = &asset.tree else {
        return vec!["a behaviour graph needs a `tree`".into()];
    };
    let mut problems = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let boolean = PinType::parse("bool").expect("bool is a type");
    let function = |name: &str| asset.functions.iter().find(|f| f.name == name);
    for node in tree.walk() {
        let at = format!("tree node {}", node.id);
        if !seen.insert(node.id) {
            problems.push(format!("{at}: the id is used twice"));
        }
        match &node.kind {
            TreeNodeKind::Task(_) if !node.children.is_empty() => {
                problems.push(format!("{at}: a task has no children"));
            }
            TreeNodeKind::Selector | TreeNodeKind::Sequence | TreeNodeKind::Parallel(_)
                if node.children.is_empty() =>
            {
                problems.push(format!("{at}: a composite needs children"));
            }
            _ => {}
        }
        if let TreeNodeKind::Task(Task::Function(name)) = &node.kind {
            match function(name) {
                None => problems.push(format!("{at}: there is no function `{name}`")),
                Some(f)
                    if !f.inputs.is_empty()
                        || f.outputs.len() > 1
                        || f.outputs.first().is_some_and(|o| o.ty != boolean) =>
                {
                    problems.push(format!(
                        "{at}: `{name}` must take nothing and answer a bool or nothing"
                    ));
                }
                _ => {}
            }
        }
        if let TreeNodeKind::Task(
            Task::Latent { function, .. } | Task::External(function) | Task::Ability(function),
        ) = &node.kind
            && function.is_empty()
        {
            problems.push(format!("{at}: the task names nothing"));
        }
        for decorator in &node.decorators {
            match decorator {
                Decorator::Condition { function: name, .. } => match function(name) {
                    None => problems.push(format!("{at}: there is no function `{name}`")),
                    Some(f)
                        if !f.inputs.is_empty()
                            || f.outputs.len() != 1
                            || f.outputs[0].ty != boolean =>
                    {
                        problems.push(format!(
                            "{at}: the condition `{name}` must take nothing and answer a bool"
                        ));
                    }
                    _ => {}
                },
                Decorator::Observer { key, .. } if key.is_empty() => {
                    problems.push(format!("{at}: the observer names no key"));
                }
                Decorator::Service {
                    function: name,
                    every,
                } => {
                    if !(every.is_finite() && *every >= 0.0) {
                        problems.push(format!("{at}: a service's `every` can't be negative"));
                    }
                    match function(name) {
                        None => problems.push(format!("{at}: there is no function `{name}`")),
                        Some(f) if !f.inputs.is_empty() => {
                            problems.push(format!("{at}: the service `{name}` must take nothing"))
                        }
                        _ => {}
                    }
                }
                Decorator::Tags { of, query, .. } => {
                    let parsed = TagQuery::parse(query);
                    if parsed.is_empty() {
                        problems.push(format!("{at}: the tag condition asks for no tag"));
                    }
                    for tag in parsed.all.iter().chain(&parsed.any).chain(&parsed.none) {
                        if !ackee_gameplay::tags::is_valid(tag) {
                            problems.push(format!("{at}: `{tag}` is not a tag"));
                        }
                    }
                    if matches!(of, TagSubject::Key(key) if key.is_empty()) {
                        problems.push(format!("{at}: the tag condition names no key"));
                    }
                }
                Decorator::Cooldown(s) | Decorator::TimeLimit(s) if s.is_nan() || *s < 0.0 => {
                    problems.push(format!("{at}: a time can't be negative"));
                }
                _ => {}
            }
        }
        if !node.completed.is_empty() {
            match function(&node.completed) {
                None => problems.push(format!("{at}: there is no function `{}`", node.completed)),
                Some(f)
                    if f.inputs.len() != 1
                        || f.inputs[0].ty != boolean
                        || !f.outputs.is_empty() =>
                {
                    problems.push(format!(
                        "{at}: the completion `{}` must take one bool and answer nothing",
                        node.completed
                    ));
                }
                _ => {}
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host answering from fixed tables, recording what it was asked.
    #[derive(Default)]
    struct Script {
        keys: BTreeMap<String, bool>,
        conditions: BTreeMap<String, bool>,
        /// Ticks each latent task runs before it succeeds.
        lengths: BTreeMap<String, u32>,
        polls: BTreeMap<NodeId, u32>,
        log: Vec<String>,
        /// Each subject's gameplay tags: the agent's under "", a key's entity under its key.
        tags: BTreeMap<String, ackee_gameplay::tags::TagSet>,
    }

    impl TreeHost for Script {
        fn tags_match(&mut self, of: &TagSubject, query: &TagQuery) -> bool {
            let name = match of {
                TagSubject::Agent => "",
                TagSubject::Key(key) => key.as_str(),
            };
            self.tags.get(name).is_some_and(|tags| query.matches(tags))
        }

        fn condition(&mut self, function: &str) -> bool {
            self.conditions.get(function).copied().unwrap_or(false)
        }

        fn key_set(&mut self, key: &str) -> bool {
            self.keys.get(key).copied().unwrap_or(false)
        }

        fn start(&mut self, node: NodeId, task: &Task) -> Status {
            self.log.push(format!("start {node}"));
            match task {
                Task::Function(f) => Status::finished(self.condition(f)),
                _ => {
                    self.polls.insert(node, 0);
                    Status::Running
                }
            }
        }

        fn poll(&mut self, node: NodeId, task: &Task) -> Status {
            let Task::Latent { function, .. } = task else {
                return Status::Running;
            };
            let polls = self.polls.entry(node).or_default();
            *polls += 1;
            if *polls >= self.lengths.get(function).copied().unwrap_or(1) {
                Status::Succeeded
            } else {
                Status::Running
            }
        }

        fn abort(&mut self, node: NodeId, _: &Task) {
            self.log.push(format!("abort {node}"));
        }

        fn completed(&mut self, node: NodeId, _: &str, succeeded: bool) {
            self.log.push(format!("completed {node} {succeeded}"));
        }

        fn service(&mut self, node: NodeId, function: &str) {
            self.log.push(format!("service {node} {function}"));
        }
    }

    fn latent(id: u32, function: &str) -> TreeNode {
        TreeNode::new(
            id,
            TreeNodeKind::Task(Task::Latent {
                function: function.into(),
                args: BTreeMap::new(),
            }),
        )
    }

    fn observer(key: &str, aborts: Aborts) -> Decorator {
        Decorator::Observer {
            key: key.into(),
            condition: KeyCondition::IsSet,
            aborts,
        }
    }

    #[test]
    fn a_sequence_runs_its_tasks_in_turn() {
        let tree = TreeNode::new(1, TreeNodeKind::Sequence).with_children(vec![
            TreeNode::new(2, TreeNodeKind::Task(Task::Wait(0.5))),
            latent(3, "move_to"),
        ]);
        let mut host = Script::default();
        host.lengths.insert("move_to".into(), 2);
        let mut runner = TreeRunner::new();
        let mut branches = Vec::new();
        for _ in 0..6 {
            runner.tick(&tree, &mut host, 0.25);
            branches.push(runner.running_branch(&tree));
        }
        let ids = |v: &[u32]| v.iter().map(|&i| NodeId(i)).collect::<Vec<_>>();
        assert_eq!(
            branches,
            vec![
                ids(&[1, 2]),
                ids(&[1, 2]),
                ids(&[1, 3]),
                ids(&[1, 3]),
                ids(&[]),
                ids(&[1, 2]),
            ]
        );
        assert_eq!(runner.last_result(), Some(true));
    }

    #[test]
    fn a_selector_falls_through_failed_conditions() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            latent(2, "attack").with_decorator(Decorator::Condition {
                function: "can_attack".into(),
                invert: false,
            }),
            latent(3, "patrol"),
        ]);
        let mut host = Script::default();
        let mut runner = TreeRunner::new();
        runner.tick(&tree, &mut host, 0.1);
        assert_eq!(runner.running_branch(&tree), vec![NodeId(1), NodeId(3)]);
    }

    #[test]
    fn an_observer_aborts_a_lower_branch_without_completing_it() {
        let mut patrol = latent(3, "patrol");
        patrol.completed = "patrolled".into();
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            latent(2, "chase").with_decorator(observer("target", Aborts::Lower)),
            patrol,
        ]);
        let mut host = Script::default();
        host.lengths.insert("patrol".into(), 100);
        host.lengths.insert("chase".into(), 100);
        let mut runner = TreeRunner::new();
        runner.tick(&tree, &mut host, 0.1);
        runner.tick(&tree, &mut host, 0.1);
        assert_eq!(runner.running_branch(&tree), vec![NodeId(1), NodeId(3)]);
        host.keys.insert("target".into(), true);
        runner.tick(&tree, &mut host, 0.1);
        assert_eq!(runner.running_branch(&tree), vec![NodeId(1), NodeId(2)]);
        assert_eq!(host.log, vec!["start 3", "abort 3", "start 2"]);
    }

    #[test]
    fn an_observer_aborts_its_own_node_when_the_key_clears() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            latent(2, "chase").with_decorator(observer("target", Aborts::Own)),
            latent(3, "patrol"),
        ]);
        let mut host = Script::default();
        host.lengths.insert("patrol".into(), 100);
        host.lengths.insert("chase".into(), 100);
        host.keys.insert("target".into(), true);
        let mut runner = TreeRunner::new();
        runner.tick(&tree, &mut host, 0.1);
        host.keys.insert("target".into(), false);
        runner.tick(&tree, &mut host, 0.1);
        assert_eq!(runner.running_branch(&tree), vec![NodeId(1), NodeId(3)]);
        assert_eq!(host.log, vec!["start 2", "abort 2", "start 3"]);
    }

    #[test]
    fn loops_cooldowns_and_time_limits_count_steps() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            TreeNode::new(2, TreeNodeKind::Task(Task::Wait(0.0)))
                .with_decorator(Decorator::Cooldown(1.0)),
            latent(3, "idle")
                .with_decorator(Decorator::TimeLimit(0.5))
                .with_decorator(Decorator::Loop(0)),
        ]);
        let mut host = Script::default();
        host.lengths.insert("idle".into(), 100);
        let mut runner = TreeRunner::new();
        let mut first = Vec::new();
        for _ in 0..12 {
            runner.tick(&tree, &mut host, 0.25);
            first.push(runner.running_branch(&tree));
        }
        // The wait succeeds at once and cools down for four steps; idle runs meanwhile and is
        // cut off by its limit after two.
        assert_eq!(first[0], Vec::<NodeId>::new());
        assert_eq!(first[1], vec![NodeId(1), NodeId(3)]);
        assert_eq!(host.log.iter().filter(|l| *l == "abort 3").count(), 3);
    }

    #[test]
    fn a_parallel_ends_its_other_children() {
        let tree = TreeNode::new(1, TreeNodeKind::Parallel(ParallelPolicy::Any))
            .with_children(vec![latent(2, "shoot"), latent(3, "strafe")]);
        let mut host = Script::default();
        host.lengths.insert("shoot".into(), 2);
        host.lengths.insert("strafe".into(), 100);
        let mut runner = TreeRunner::new();
        assert_eq!(runner.tick(&tree, &mut host, 0.1), Status::Running);
        assert_eq!(runner.tick(&tree, &mut host, 0.1), Status::Running);
        assert_eq!(runner.tick(&tree, &mut host, 0.1), Status::Succeeded);
        assert_eq!(host.log, vec!["start 2", "start 3", "abort 3"]);
    }

    fn tags(of: TagSubject, query: &str, aborts: Aborts) -> Decorator {
        Decorator::Tags {
            of,
            query: query.into(),
            aborts,
        }
    }

    /// Phase 54a: a branch is entered on the agent's tags, a parent tag matching its children,
    /// and a `!` keeping it out.
    #[test]
    fn a_tag_condition_gates_a_branch_on_the_agents_tags() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            latent(2, "flee").with_decorator(tags(
                TagSubject::Agent,
                "Status, !Status.Dead",
                Aborts::None,
            )),
            latent(3, "patrol"),
        ]);
        let run = |agent: &[&str]| {
            let mut host = Script::default();
            host.lengths.insert("flee".into(), 100);
            host.lengths.insert("patrol".into(), 100);
            host.tags.insert(
                String::new(),
                ackee_gameplay::tags::TagSet::of(agent.iter().copied()),
            );
            let mut runner = TreeRunner::new();
            runner.tick(&tree, &mut host, 0.1);
            runner.running_branch(&tree)
        };
        assert_eq!(run(&["Status.Burning"]), vec![NodeId(1), NodeId(2)]);
        assert_eq!(
            run(&["Status.Burning", "Status.Dead"]),
            vec![NodeId(1), NodeId(3)]
        );
        assert_eq!(run(&["Team.Red"]), vec![NodeId(1), NodeId(3)]);
        assert_eq!(run(&[]), vec![NodeId(1), NodeId(3)]);
    }

    /// Phase 54a: a condition on the target a key holds aborts a lower branch once the target
    /// is tagged, and its own node once it no longer is, as an observer's aborts do.
    #[test]
    fn a_tag_condition_on_the_target_aborts_like_an_observer() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            latent(2, "attack").with_decorator(tags(
                TagSubject::Key("target".into()),
                "?Team.Red, ?Team.Blue",
                Aborts::Both,
            )),
            latent(3, "patrol"),
        ]);
        let mut host = Script::default();
        host.lengths.insert("attack".into(), 100);
        host.lengths.insert("patrol".into(), 100);
        let mut runner = TreeRunner::new();
        let mut branches = Vec::new();
        for tick in 0..6 {
            match tick {
                2 => {
                    host.tags.insert(
                        "target".into(),
                        ackee_gameplay::tags::TagSet::of(["Team.Blue.Scout"]),
                    );
                }
                4 => {
                    host.tags.insert(
                        "target".into(),
                        ackee_gameplay::tags::TagSet::of(["Team.Green"]),
                    );
                }
                _ => {}
            }
            runner.tick(&tree, &mut host, 0.1);
            branches.push(runner.running_branch(&tree).last().copied());
        }
        assert_eq!(
            branches,
            [3, 3, 2, 2, 3, 3].map(|id| Some(NodeId(id))).to_vec()
        );
        assert_eq!(
            host.log,
            vec!["start 3", "abort 3", "start 2", "abort 2", "start 3"]
        );
    }

    #[test]
    fn a_tag_condition_is_checked_and_round_trips() {
        let text = r#"(id: 1, kind: task(external("bite")),
            decorators: [tags(of: key("target"), query: "Prey, !Status.Dead", aborts: own)])"#;
        let tree: TreeNode = ron::from_str(text).unwrap();
        assert_eq!(
            tree.decorators,
            vec![tags(
                TagSubject::Key("target".into()),
                "Prey, !Status.Dead",
                Aborts::Own
            )]
        );
        let back: TreeNode = ron::from_str(&ron::to_string(&tree).unwrap()).unwrap();
        assert_eq!(back, tree);
        let agent: TreeNode =
            ron::from_str(r#"(id: 1, kind: task(wait(1.0)), decorators: [tags(query: "A")])"#)
                .unwrap();
        assert_eq!(
            agent.decorators,
            vec![tags(TagSubject::Agent, "A", Aborts::None)]
        );
        let asset = GraphAsset {
            tree: Some(
                TreeNode::new(1, TreeNodeKind::Task(Task::Wait(1.0)))
                    .with_decorator(tags(TagSubject::Agent, "Bad..Tag", Aborts::None))
                    .with_decorator(tags(TagSubject::Key(String::new()), "A", Aborts::None))
                    .with_decorator(tags(TagSubject::Agent, " , ", Aborts::None)),
            ),
            ..GraphAsset::default()
        };
        let problems = check_tree(&asset);
        assert!(
            problems
                .iter()
                .any(|p| p.contains("`Bad..Tag` is not a tag")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("names no key")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("asks for no tag")),
            "{problems:?}"
        );
    }

    /// Phase 87f: a service runs as its node is entered and then on its schedule while the
    /// node runs, and stops with it.
    #[test]
    fn a_service_runs_on_entry_and_on_its_schedule_while_its_node_runs() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            latent(2, "chase")
                .with_decorator(observer("target", Aborts::Own))
                .with_decorator(Decorator::Service {
                    function: "Aim".into(),
                    every: 0.5,
                }),
            latent(3, "patrol"),
        ]);
        let run = || {
            let mut host = Script::default();
            host.lengths.insert("chase".into(), 1000);
            host.lengths.insert("patrol".into(), 1000);
            host.keys.insert("target".into(), true);
            let mut runner = TreeRunner::new();
            let mut services = Vec::new();
            for tick in 0..40 {
                if tick == 30 {
                    host.keys.insert("target".into(), false);
                }
                runner.tick(&tree, &mut host, 0.1);
                let count = host.log.iter().filter(|l| l.starts_with("service")).count();
                services.push(count);
            }
            (services, host.log)
        };
        let (services, log) = run();
        // On entry at tick 0, then at 0.5 s steps: ticks 5, 10, 15, 20 and 25; none after the
        // observer ends the chase at tick 30.
        assert_eq!(services[0], 1);
        assert_eq!(services[4], 1);
        assert_eq!(services[5], 2);
        assert_eq!(services[29], 6);
        assert_eq!(services[39], 6);
        assert_eq!((services, log), run(), "the same every run");
    }

    #[test]
    fn an_ability_task_is_checked_and_named() {
        let text = r#"(id: 1, kind: task(ability("abilities/dash.ability.ron")),
            decorators: [service(function: "Aim", every: 0.25)])"#;
        let tree: TreeNode = ron::from_str(text).unwrap();
        assert_eq!(tree.label(), "dash");
        let asset = GraphAsset {
            tree: Some(tree),
            ..GraphAsset::default()
        };
        let problems = check_tree(&asset);
        assert!(
            problems.iter().any(|p| p.contains("no function `Aim`")),
            "{problems:?}"
        );
    }

    #[test]
    fn trees_read_and_write_as_ron() {
        let text = r#"(
            id: 1,
            kind: selector,
            children: [
                (id: 2, kind: task(latent(function: "move_to", args: {"goal": key("target_location")})),
                 decorators: [observer(key: "target_location", aborts: lower), time_limit(5.0)],
                 completed: "arrived"),
                (id: 3, kind: task(wait(2.0)), decorators: [loop(0), cooldown(1.0)]),
                (id: 4, kind: parallel(any), children: [(id: 5, kind: task(external("taunt")))]),
            ],
        )"#;
        let tree: TreeNode = ron::from_str(text).unwrap();
        assert_eq!(tree.walk().len(), 5);
        let back: TreeNode = ron::from_str(&ron::to_string(&tree).unwrap()).unwrap();
        assert_eq!(back, tree);
    }
}
