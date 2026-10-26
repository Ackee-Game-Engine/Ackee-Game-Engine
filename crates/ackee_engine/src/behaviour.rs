//! Behaviour trees on agents (Phase 45a): the `behaviour` scene section, the tree's running
//! tasks, and the fixed-step system that ticks them.
//!
//! An entity with a [`Behaviour`] runs the tree of a `*.behaviour.ron` asset (see
//! [`ackee_graph::behaviour`]) once a fixed step, at
//! [`BEHAVIOURS`](crate::game::labels::BEHAVIOURS): after the scripts' fixed tick and the
//! perception that fills its blackboard, before the animation and the physics that act on
//! what it decided. The tree's functions -- conditions, function tasks, completions -- are
//! compiled against the same registry as component graphs and run through the script host
//! for the agent, so they reach every engine function, the blackboard's among them. Latent
//! tasks call the latent engine function's start, then its poll once a step, and its cancel
//! when the tree aborts them; external tasks wait for gameplay code to finish them
//! ([`finish_task`]).
//!
//! **Determinism.** Agents are walked in entity order, the tree's state is keyed by node id in
//! ordered maps, and the runner counts the fixed step alone, so a replay runs the same branches
//! on the same ticks. Only the machine with authority thinks: a client's agents keep the
//! branch the server replicates to them through their blackboards, and run no tree.
//!
//! **Debugging.** Each agent keeps the running branch and a short trace of the ticks it changed
//! on ([`running_branch`], [`branch_trace`]); the editor highlights the branch on the tree.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_core::FixedTime;
use ackee_ecs::{Component, Entity, World};
use ackee_graph::behaviour::{Status, Task, TaskArg, TreeHost, TreeNode, TreeRunner};
use ackee_graph::{GraphAsset, Host, Instance, NodeId, NodeRegistry, Program, Value, vm};
use ackee_reflect::PropertyValue;
use ackee_script_host::ScriptHost;

/// How many branch changes an agent remembers for the debugger.
pub const TRACE_LENGTH: usize = 256;

/// A compiled tree: what [`Behaviour`]s of the same file share.
#[derive(Debug)]
pub struct BehaviourTree {
    /// The file, relative to the asset root, as the scene names it.
    pub path: String,
    pub tree: TreeNode,
    /// The asset's functions; `None` for a tree that calls none.
    pub program: Option<Arc<Program>>,
}

/// A task the tree is waiting on.
#[derive(Debug, Clone, PartialEq)]
enum RunningTask {
    /// A latent engine function: its handle and the arguments it started with, which its poll
    /// and cancel take again.
    Latent {
        function: String,
        handle: u64,
        args: Vec<Value>,
    },
    /// Gameplay code finishes it.
    External { name: String, result: Option<bool> },
    /// An activation of one of the agent's abilities (Phase 87b).
    Ability { id: u64 },
}

/// One tick the running branch changed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchChange {
    /// The tree's tick count.
    pub tick: u64,
    pub branch: Vec<NodeId>,
}

/// An agent's behaviour tree.
#[derive(Debug, Default)]
pub struct Behaviour {
    /// The file, relative to the asset root.
    pub path: String,
    /// Whether the tree is ticked. Stopping it aborts what runs on the next fixed step.
    pub running: bool,
    tree: Option<Arc<BehaviourTree>>,
    /// The file did not load or compile; it is not tried again until the path changes.
    failed: bool,
    runner: TreeRunner,
    instance: Option<Instance>,
    tasks: BTreeMap<NodeId, RunningTask>,
    trace: VecDeque<BranchChange>,
}

impl Component for Behaviour {}

impl Behaviour {
    pub fn new(path: impl Into<String>, running: bool) -> Self {
        Self {
            path: path.into(),
            running,
            ..Self::default()
        }
    }

    /// The tree, once it has loaded.
    pub fn tree(&self) -> Option<&Arc<BehaviourTree>> {
        self.tree.as_ref()
    }

    /// The running branch, depth first: what the debugger highlights.
    pub fn running_branch(&self) -> Vec<NodeId> {
        match &self.tree {
            Some(tree) => self.runner.running_branch(&tree.tree),
            None => Vec::new(),
        }
    }

    /// The last [`TRACE_LENGTH`] ticks the running branch changed on, oldest first.
    pub fn trace(&self) -> impl Iterator<Item = &BranchChange> {
        self.trace.iter()
    }

    /// How many times the tree has been ticked.
    pub fn ticks(&self) -> u64 {
        self.runner.ticks()
    }

    /// The external tasks running, in node order.
    pub fn external_tasks(&self) -> Vec<&str> {
        self.tasks
            .values()
            .filter_map(|t| match t {
                RunningTask::External { name, result: None } => Some(name.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// Trees by file, compiled once.
#[derive(Debug, Default)]
pub struct BehaviourTrees(pub BTreeMap<PathBuf, Arc<BehaviourTree>>);

/// Loads and compiles a behaviour asset: the tree, checked, and its functions compiled against
/// `registry`.
pub fn compile_behaviour(
    path: &Path,
    relative: &str,
    registry: &NodeRegistry,
) -> Result<BehaviourTree, String> {
    let asset = GraphAsset::load(path).map_err(|e| e.to_string())?;
    if !asset.is_behaviour() {
        return Err(format!("`{}` is not a behaviour graph", path.display()));
    }
    let problems: Vec<String> = asset
        .validate()
        .into_iter()
        .filter(|d| d.severity == ackee_graph::Severity::Error)
        .map(|d| d.to_string())
        .collect();
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let tree = asset.tree.clone().expect("validated above");
    let program = if asset.functions.is_empty() {
        None
    } else {
        let output = asset.compile(registry);
        let Some(graph) = output.graph.clone() else {
            let errors: Vec<String> = output.errors().map(ToString::to_string).collect();
            return Err(errors.join("; "));
        };
        Some(Arc::new(Program::new(graph)))
    };
    Ok(BehaviourTree {
        path: relative.to_owned(),
        tree,
        program,
    })
}

/// A graph host for a world without a script host: the tree's functions can do arithmetic
/// and nothing else. A state graph's are run the same way (Phase 87a).
pub(crate) struct Bare;

impl Host for Bare {
    fn call_native(&mut self, name: &str, _: &[Value]) -> Result<Option<Value>, String> {
        Err(format!("no script host for `{name}`"))
    }

    fn call_component(
        &mut self,
        _: u64,
        c: &str,
        f: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err(format!("no script host for `{c}.{f}`"))
    }

    fn call_library(&mut self, l: &str, f: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err(format!("no script host for `{l}.{f}`"))
    }

    fn get_field(&mut self, _: u64, c: &str, f: &str) -> Result<Value, String> {
        Err(format!("no script host for `{c}.{f}`"))
    }

    fn set_field(&mut self, _: u64, c: &str, f: &str, _: &Value) -> Result<(), String> {
        Err(format!("no script host for `{c}.{f}`"))
    }
}

/// What the tree asks of one agent's world.
struct AgentHost<'a> {
    world: &'a mut World,
    script: Option<&'a mut ScriptHost>,
    entity: Entity,
    tree: &'a BehaviourTree,
    /// The asset's functions' state; `None` for a tree without functions.
    instance: Option<&'a mut Instance>,
    tasks: &'a mut BTreeMap<NodeId, RunningTask>,
}

impl AgentHost<'_> {
    fn report(&self, node: NodeId, error: impl std::fmt::Display) {
        ackee_core::log::error!(
            target: "behaviour",
            tree = %self.tree.path,
            node = node.0,
            %error,
            "a behaviour task failed"
        );
    }

    /// Runs one of the asset's functions for the agent.
    fn call(&mut self, function: &str, args: &[Value]) -> Result<Vec<Value>, String> {
        let (Some(program), Some(instance)) =
            (self.tree.program.as_deref(), self.instance.as_deref_mut())
        else {
            return Err(format!("the tree has no function `{function}`"));
        };
        let mut run = |host: &mut dyn Host| {
            vm::call(program, instance, host, function, args).map_err(|e| e.to_string())
        };
        match self.script.as_deref_mut() {
            Some(script) => script.with_graph_host(self.world, self.entity, run),
            None => run(&mut Bare),
        }
    }

    /// Calls an engine function for the agent.
    fn native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String> {
        let script = self
            .script
            .as_deref_mut()
            .ok_or_else(|| format!("no script host for `{name}`"))?;
        script.with_graph_host(self.world, self.entity, |host| host.call_native(name, args))
    }

    /// A latent task's arguments, by the function's parameters: constants, blackboard keys,
    /// and the type's zero (the agent itself, for an entity) for what the task leaves out.
    fn latent_args(
        &self,
        function: &str,
        given: &BTreeMap<String, TaskArg>,
    ) -> Result<Vec<Value>, String> {
        let script = self
            .script
            .as_deref()
            .ok_or_else(|| format!("no script host for `{function}`"))?;
        let poll = ackee_graph::latent_poll_name(function);
        let desc = script
            .native_desc(function)
            .filter(|_| script.native_desc(&poll).is_some())
            .ok_or_else(|| format!("`{function}` is not a latent engine function"))?;
        for name in given.keys() {
            if !desc.params.iter().any(|p| &p.name == name) {
                return Err(format!("`{function}` has no parameter `{name}`"));
            }
        }
        desc.params
            .iter()
            .map(|param| {
                let value = match given.get(&param.name) {
                    None => PropertyValue::default_for(&param.ty),
                    Some(TaskArg::Value(literal)) => {
                        literal.to_value(&param.ty).ok_or_else(|| {
                            format!("`{}` of `{function}` can't be that value", param.name)
                        })?
                    }
                    Some(TaskArg::Key(key)) => {
                        let value = crate::blackboard::blackboard_get(self.world, self.entity, key)
                            .ok_or_else(|| format!("the blackboard has no key `{key}`"))?;
                        crate::blackboard::to_property(&value, &param.ty).ok_or_else(|| {
                            format!("the key `{key}` does not fit `{}`", param.name)
                        })?
                    }
                };
                Ok(Value::from(&value))
            })
            .collect()
    }
}

/// A poll's answer: whether it is done and whether it succeeded.
fn poll_answer(value: Option<Value>) -> Result<(bool, bool), String> {
    let Some(Value::Struct(fields)) = value else {
        return Err("a poll answered no outputs".into());
    };
    let field = |name: &str| {
        fields
            .iter()
            .find(|(n, _)| n == name)
            .is_some_and(|(_, v)| *v == Value::Bool(true))
    };
    Ok((field("done"), field("ok")))
}

impl TreeHost for AgentHost<'_> {
    fn condition(&mut self, function: &str) -> bool {
        match self.call(function, &[]) {
            Ok(outputs) => outputs.first() == Some(&Value::Bool(true)),
            Err(error) => {
                ackee_core::log::error!(target: "behaviour", tree = %self.tree.path, function, %error, "a condition failed");
                false
            }
        }
    }

    fn key_set(&mut self, key: &str) -> bool {
        crate::blackboard::blackboard_is_set(self.world, self.entity, key)
    }

    fn tags_match(
        &mut self,
        of: &ackee_graph::behaviour::TagSubject,
        query: &ackee_gameplay::tags::TagQuery,
    ) -> bool {
        use ackee_graph::behaviour::TagSubject;
        use ackee_scene::ai::BlackboardValue;
        let subject = match of {
            TagSubject::Agent => self.entity,
            TagSubject::Key(key) => {
                match crate::blackboard::blackboard_get(self.world, self.entity, key) {
                    Some(BlackboardValue::Entity(bits)) if bits != 0 => Entity::from_bits(bits),
                    _ => return false,
                }
            }
        };
        self.world.is_alive(subject)
            && query.matches(&ackee_scene::gameplay::tags_of(self.world, subject))
    }

    fn start(&mut self, node: NodeId, task: &Task) -> Status {
        match task {
            Task::Function(function) => match self.call(function, &[]) {
                Ok(outputs) => Status::finished(outputs.first() != Some(&Value::Bool(false))),
                Err(error) => {
                    self.report(node, error);
                    Status::Failed
                }
            },
            Task::Latent { function, args } => {
                let started = self.latent_args(function, args).and_then(|args| {
                    let handle = match self.native(function, &args)? {
                        Some(Value::U64(handle)) => handle,
                        _ => return Err(format!("`{function}` answered no handle")),
                    };
                    Ok((handle, args))
                });
                match started {
                    Ok((handle, args)) => {
                        self.tasks.insert(
                            node,
                            RunningTask::Latent {
                                function: function.clone(),
                                handle,
                                args,
                            },
                        );
                        Status::Running
                    }
                    Err(error) => {
                        self.report(node, error);
                        Status::Failed
                    }
                }
            }
            Task::External(name) => {
                self.tasks.insert(
                    node,
                    RunningTask::External {
                        name: name.clone(),
                        result: None,
                    },
                );
                Status::Running
            }
            Task::Ability(path) => {
                match crate::abilities::activate_ability(self.world, self.entity, path, false) {
                    Ok(id) => {
                        self.tasks.insert(node, RunningTask::Ability { id });
                        // An ability whose tasks all finish at once has ended already.
                        self.poll(node, task)
                    }
                    Err(error) => {
                        self.report(node, format!("`{path}` did not activate: {error}"));
                        Status::Failed
                    }
                }
            }
            // The runner counts waits itself.
            Task::Wait(_) => Status::Running,
        }
    }

    fn poll(&mut self, node: NodeId, _: &Task) -> Status {
        match self.tasks.get(&node).cloned() {
            Some(RunningTask::Latent {
                function,
                handle,
                args,
            }) => {
                let mut poll_args = vec![Value::U64(handle)];
                poll_args.extend(args);
                let answer = self
                    .native(&ackee_graph::latent_poll_name(&function), &poll_args)
                    .and_then(poll_answer);
                match answer {
                    Ok((false, _)) => Status::Running,
                    Ok((true, ok)) => {
                        self.tasks.remove(&node);
                        Status::finished(ok)
                    }
                    Err(error) => {
                        self.tasks.remove(&node);
                        self.report(node, error);
                        Status::Failed
                    }
                }
            }
            Some(RunningTask::External {
                result: Some(ok), ..
            }) => {
                self.tasks.remove(&node);
                Status::finished(ok)
            }
            Some(RunningTask::External { result: None, .. }) => Status::Running,
            Some(RunningTask::Ability { id }) => {
                let abilities = self
                    .world
                    .get::<crate::abilities::GameplayAbilities>(self.entity);
                let running = abilities.is_some_and(|a| a.0.active().iter().any(|x| x.id == id));
                if running {
                    return Status::Running;
                }
                let completed = abilities.and_then(|a| a.0.finished(id)).unwrap_or(false);
                self.tasks.remove(&node);
                Status::finished(completed)
            }
            None => Status::Failed,
        }
    }

    fn abort(&mut self, node: NodeId, _: &Task) {
        if let Some(RunningTask::Ability { id }) = self.tasks.get(&node).cloned() {
            self.tasks.remove(&node);
            if let Some(abilities) = self
                .world
                .get_mut::<crate::abilities::GameplayAbilities>(self.entity)
            {
                abilities.0.cancel_id(id);
            }
            return;
        }
        if let Some(RunningTask::Latent {
            function,
            handle,
            args,
        }) = self.tasks.remove(&node)
        {
            let cancel = ackee_graph::latent_cancel_name(&function);
            let has_cancel = self
                .script
                .as_deref()
                .is_some_and(|s| s.native_desc(&cancel).is_some());
            if has_cancel {
                let mut cancel_args = vec![Value::U64(handle)];
                cancel_args.extend(args);
                if let Err(error) = self.native(&cancel, &cancel_args) {
                    self.report(node, error);
                }
            }
        }
    }

    fn completed(&mut self, node: NodeId, function: &str, succeeded: bool) {
        if let Err(error) = self.call(function, &[Value::Bool(succeeded)]) {
            self.report(node, error);
        }
    }

    fn service(&mut self, node: NodeId, function: &str) {
        if let Err(error) = self.call(function, &[]) {
            self.report(node, error);
        }
    }
}

fn asset_root(world: &World) -> PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default()
}

/// The tree a behaviour runs, from the cache or loaded now.
fn load_tree(world: &World, path: &str) -> Result<Arc<BehaviourTree>, String> {
    let full = asset_root(world).join(path);
    if let Some(tree) = world
        .resource::<BehaviourTrees>()
        .and_then(|t| t.0.get(&full))
    {
        return Ok(tree.clone());
    }
    let registry = match world.resource::<ScriptHost>() {
        Some(host) => host.graph_registry(world),
        None => NodeRegistry::with_builtins(),
    };
    compile_behaviour(&full, path, &registry).map(Arc::new)
}

/// Ticks every agent's tree, in entity order, on the machine with authority.
pub fn update_behaviours(world: &mut World) {
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| !r.has_authority())
    {
        return;
    }
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    let mut agents: Vec<Entity> = world
        .query_ref::<(Entity, &Behaviour)>()
        .map(|(e, _)| e)
        .collect();
    if agents.is_empty() {
        return;
    }
    agents.sort_by_key(|e| e.index());
    ackee_core::profile_scope!("behaviours");
    let _memory = crate::memory_report::AI.enter();
    for entity in agents {
        let Some(mut behaviour) = world.get_mut::<Behaviour>(entity).map(std::mem::take) else {
            continue;
        };
        tick_one(world, entity, &mut behaviour, step);
        if let Some(slot) = world.get_mut::<Behaviour>(entity) {
            *slot = behaviour;
        }
    }
}

fn tick_one(world: &mut World, entity: Entity, behaviour: &mut Behaviour, step: f32) {
    if behaviour
        .tree
        .as_ref()
        .is_some_and(|t| t.path != behaviour.path)
    {
        // Another tree: what ran under the old one is dropped with it.
        behaviour.tree = None;
        behaviour.failed = false;
        behaviour.runner = TreeRunner::new();
        behaviour.instance = None;
        behaviour.tasks.clear();
    }
    if behaviour.tree.is_none() && !behaviour.failed && !behaviour.path.is_empty() {
        match load_tree(world, &behaviour.path) {
            Ok(tree) => {
                let full = asset_root(world).join(&behaviour.path);
                if world.resource::<BehaviourTrees>().is_none() {
                    world.insert_resource(BehaviourTrees::default());
                }
                if let Some(cache) = world.resource_mut::<BehaviourTrees>() {
                    cache.0.insert(full, tree.clone());
                }
                behaviour.tree = Some(tree);
            }
            Err(error) => {
                ackee_core::log::error!(target: "behaviour", tree = %behaviour.path, %error, "the behaviour tree did not load");
                behaviour.failed = true;
            }
        }
    }
    let Some(tree) = behaviour.tree.clone() else {
        return;
    };
    let ticking = behaviour.running;
    let stopping = !ticking && !behaviour.runner.running_branch(&tree.tree).is_empty();
    if !ticking && !stopping {
        return;
    }
    if behaviour.instance.is_none() {
        behaviour.instance = tree.program.as_ref().map(|p| p.instantiate());
    }
    let instance = behaviour.instance.as_mut();
    let run = |world: &mut World, script: Option<&mut ScriptHost>| {
        let mut host = AgentHost {
            world,
            script,
            entity,
            tree: &tree,
            instance,
            tasks: &mut behaviour.tasks,
        };
        if ticking {
            behaviour.runner.tick(&tree.tree, &mut host, step);
        } else {
            behaviour.runner.stop(&tree.tree, &mut host);
        }
    };
    if world.resource::<ScriptHost>().is_some() {
        world.resource_scope::<ScriptHost, _>(|world, script| run(world, Some(script)));
    } else {
        run(world, None);
    }
    let branch = behaviour.runner.running_branch(&tree.tree);
    if behaviour
        .trace
        .back()
        .is_none_or(|last| last.branch != branch)
    {
        if behaviour.trace.len() == TRACE_LENGTH {
            behaviour.trace.pop_front();
        }
        behaviour.trace.push_back(BranchChange {
            tick: behaviour.runner.ticks(),
            branch,
        });
    }
}

/// Gives an entity a tree to run, replacing any it had. Whether the entity is alive.
pub fn start_behaviour(world: &mut World, entity: Entity, path: &str) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    match world.get_mut::<Behaviour>(entity) {
        Some(behaviour) => {
            behaviour.path = path.to_owned();
            behaviour.running = true;
            true
        }
        None => world.insert(entity, Behaviour::new(path, true)).is_ok(),
    }
}

/// Starts or stops an entity's tree. Stopping aborts what runs, on the next fixed step.
/// Whether the entity has a tree.
pub fn set_behaviour_running(world: &mut World, entity: Entity, running: bool) -> bool {
    match world.get_mut::<Behaviour>(entity) {
        Some(behaviour) => {
            behaviour.running = running;
            true
        }
        None => false,
    }
}

/// Whether an entity's tree is ticking.
pub fn behaviour_running(world: &World, entity: Entity) -> bool {
    world.get::<Behaviour>(entity).is_some_and(|b| b.running)
}

/// The first external task an entity's tree is waiting on, in node order.
pub fn current_task(world: &World, entity: Entity) -> Option<String> {
    let behaviour = world.get::<Behaviour>(entity)?;
    behaviour.external_tasks().first().map(|s| (*s).to_owned())
}

/// Finishes the running external task `name`: the tree sees it end on its next step. Whether
/// one by that name was running.
pub fn finish_task(world: &mut World, entity: Entity, name: &str, succeeded: bool) -> bool {
    let Some(behaviour) = world.get_mut::<Behaviour>(entity) else {
        return false;
    };
    for task in behaviour.tasks.values_mut() {
        if let RunningTask::External {
            name: running,
            result,
        } = task
            && running == name
            && result.is_none()
        {
            *result = Some(succeeded);
            return true;
        }
    }
    false
}

/// The running branch of an entity's tree, depth first.
pub fn running_branch(world: &World, entity: Entity) -> Vec<NodeId> {
    world
        .get::<Behaviour>(entity)
        .map(Behaviour::running_branch)
        .unwrap_or_default()
}

/// The ticks an entity's running branch changed on, oldest first.
pub fn branch_trace(world: &World, entity: Entity) -> Vec<BranchChange> {
    world
        .get::<Behaviour>(entity)
        .map(|b| b.trace().cloned().collect())
        .unwrap_or_default()
}
