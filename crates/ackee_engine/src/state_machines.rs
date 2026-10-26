//! State graphs on entities (Phase 87a): the `state_machine` scene section, the events it
//! hears, and the fixed-step system that steps each machine.
//!
//! An entity with a [`StateMachine`] runs the machine of a `*.states.ron` asset (see
//! [`ackee_graph::state_graph`]) once a fixed step, at
//! [`BEHAVIOURS`](crate::game::labels::BEHAVIOURS), straight after the behaviour trees: after
//! the scripts' fixed tick and the perception, before the animation and the physics. The
//! machine's functions -- enter, tick, exit, conditions and scores -- are compiled against the
//! same registry as component graphs and run through the script host for the entity, as a
//! behaviour tree's are, so they reach every engine function.
//!
//! **Events** reach a machine three ways: [`send_event`] (the engine's, and gameplay's once the
//! ABI carries it), a blackboard key the machine binds (`Key`), which any gameplay language
//! sets and the machine consumes, and an input action pressed this step (`Action`). Bound
//! sources are read before each step, in the order the machine lists them.
//!
//! **Determinism.** Machines are stepped in entity order and count whole fixed steps; only the
//! machine with authority steps them, as with behaviour trees.
//!
//! **Debugging.** Each machine keeps the state it is in and its last changes
//! ([`current_state`], [`state_trace`]); the editor shows them on the graph.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_core::FixedTime;
use ackee_ecs::{Component, Entity, World};
use ackee_graph::state_graph::{EventSource, StateChange, StateGraph, StateHost, StateRunner};
use ackee_graph::{GraphAsset, Host, Instance, NodeRegistry, Program, Value, vm};
use ackee_script_host::ScriptHost;

/// A compiled state graph: what [`StateMachine`]s of the same file share.
#[derive(Debug)]
pub struct CompiledMachine {
    /// The file, relative to the asset root, as the scene names it.
    pub path: String,
    pub machine: StateGraph,
    /// The asset's functions; `None` for a machine that calls none.
    pub program: Option<Arc<Program>>,
}

/// An entity's state graph.
#[derive(Debug, Default)]
pub struct StateMachine {
    /// The file, relative to the asset root.
    pub path: String,
    /// Whether it is stepped.
    pub running: bool,
    machine: Option<Arc<CompiledMachine>>,
    /// The file did not load or compile; it is not tried again until the path changes.
    failed: bool,
    runner: StateRunner,
    instance: Option<Instance>,
}

impl Component for StateMachine {}

impl StateMachine {
    pub fn new(path: impl Into<String>, running: bool) -> Self {
        Self {
            path: path.into(),
            running,
            ..Self::default()
        }
    }

    /// The machine, once it has loaded.
    pub fn machine(&self) -> Option<&Arc<CompiledMachine>> {
        self.machine.as_ref()
    }

    /// The state it is in.
    pub fn current(&self) -> Option<&str> {
        let machine = self.machine.as_ref()?;
        self.runner.current(&machine.machine)
    }

    /// Its last changes, oldest first.
    pub fn trace(&self) -> impl Iterator<Item = &StateChange> {
        self.runner.trace()
    }

    pub fn ticks(&self) -> u64 {
        self.runner.ticks()
    }
}

/// Machines by file, compiled once.
#[derive(Debug, Default)]
pub struct CompiledMachines(pub BTreeMap<PathBuf, Arc<CompiledMachine>>);

/// Loads and compiles a state graph: the machine, checked, and its functions compiled against
/// `registry`.
pub fn compile_machine(
    path: &Path,
    relative: &str,
    registry: &NodeRegistry,
) -> Result<CompiledMachine, String> {
    let asset = GraphAsset::load(path).map_err(|e| e.to_string())?;
    if !asset.is_state_machine() {
        return Err(format!("`{}` is not a state graph", path.display()));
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
    let machine = asset.machine.clone().expect("validated above");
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
    Ok(CompiledMachine {
        path: relative.to_owned(),
        machine,
        program,
    })
}

/// What a machine asks of its entity's world.
struct EntityHost<'a> {
    world: &'a mut World,
    script: Option<&'a mut ScriptHost>,
    entity: Entity,
    machine: &'a CompiledMachine,
    instance: Option<&'a mut Instance>,
}

impl EntityHost<'_> {
    fn call(&mut self, function: &str) -> Result<Vec<Value>, String> {
        let (Some(program), Some(instance)) = (
            self.machine.program.as_deref(),
            self.instance.as_deref_mut(),
        ) else {
            return Err(format!("the machine has no function `{function}`"));
        };
        let mut run = |host: &mut dyn Host| {
            vm::call(program, instance, host, function, &[]).map_err(|e| e.to_string())
        };
        match self.script.as_deref_mut() {
            Some(script) => script.with_graph_host(self.world, self.entity, run),
            None => run(&mut crate::behaviour::Bare),
        }
    }

    fn report(&self, function: &str, error: &str) {
        ackee_core::log::error!(
            target: "state_machine",
            machine = %self.machine.path,
            function,
            %error,
            "a state graph function failed"
        );
    }
}

impl StateHost for EntityHost<'_> {
    fn run(&mut self, function: &str) {
        if let Err(error) = self.call(function) {
            self.report(function, &error);
        }
    }

    fn condition(&mut self, function: &str) -> bool {
        match self.call(function) {
            Ok(outputs) => outputs.first() == Some(&Value::Bool(true)),
            Err(error) => {
                self.report(function, &error);
                false
            }
        }
    }

    fn score(&mut self, function: &str) -> f32 {
        match self.call(function) {
            Ok(outputs) => match outputs.first() {
                Some(Value::F32(v)) => *v,
                Some(Value::F64(v)) => *v as f32,
                _ => 0.0,
            },
            Err(error) => {
                self.report(function, &error);
                0.0
            }
        }
    }
}

fn asset_root(world: &World) -> PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default()
}

/// The machine a state graph runs, from the cache or loaded now.
fn load_machine(world: &mut World, path: &str) -> Result<Arc<CompiledMachine>, String> {
    let full = asset_root(world).join(path);
    if let Some(machine) = world
        .resource::<CompiledMachines>()
        .and_then(|m| m.0.get(&full))
    {
        return Ok(machine.clone());
    }
    let registry = match world.resource::<ScriptHost>() {
        Some(host) => host.graph_registry(world),
        None => NodeRegistry::with_builtins(),
    };
    let machine = Arc::new(compile_machine(&full, path, &registry)?);
    if world.resource::<CompiledMachines>().is_none() {
        world.insert_resource(CompiledMachines::default());
    }
    if let Some(cache) = world.resource_mut::<CompiledMachines>() {
        cache.0.insert(full, machine.clone());
    }
    Ok(machine)
}

/// The events an entity's bound sources raise this step, in the machine's order: set keys
/// (put back to their zero) and actions pressed.
fn bound_events(world: &mut World, entity: Entity, machine: &StateGraph) -> Vec<String> {
    let mut events = Vec::new();
    for binding in &machine.events {
        let raised = match &binding.source {
            EventSource::Key(key) => {
                let set = crate::blackboard::blackboard_is_set(world, entity, key);
                if set {
                    crate::blackboard::blackboard_clear(world, entity, key);
                }
                set
            }
            EventSource::Action(action) => match (
                world.resource::<ackee_platform::InputMap>(),
                world.resource::<ackee_platform::Input>(),
            ) {
                (Some(map), Some(input)) => map.action_pressed(input, action),
                _ => false,
            },
        };
        if raised {
            events.push(binding.event.clone());
        }
    }
    events
}

/// Steps every entity's machine, in entity order, on the machine with authority.
pub fn update_state_machines(world: &mut World) {
    if world
        .resource::<ackee_net::NetRole>()
        .is_some_and(|r| !r.has_authority())
    {
        return;
    }
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &StateMachine)>()
        .map(|(e, _)| e)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_by_key(|e| e.index());
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    ackee_core::profile_scope!("state machines");
    let _memory = crate::memory_report::AI.enter();
    for entity in entities {
        let Some(mut machine) = world.get_mut::<StateMachine>(entity).map(std::mem::take) else {
            continue;
        };
        step_one(world, entity, &mut machine, step);
        if let Some(slot) = world.get_mut::<StateMachine>(entity) {
            *slot = machine;
        }
    }
}

fn step_one(world: &mut World, entity: Entity, state: &mut StateMachine, step: f32) {
    if state.machine.as_ref().is_some_and(|m| m.path != state.path) {
        state.machine = None;
        state.failed = false;
        state.runner.reset();
        state.instance = None;
    }
    if state.machine.is_none() && !state.failed && !state.path.is_empty() {
        match load_machine(world, &state.path) {
            Ok(machine) => state.machine = Some(machine),
            Err(error) => {
                ackee_core::log::error!(target: "state_machine", machine = %state.path, %error, "the state graph did not load");
                state.failed = true;
            }
        }
    }
    let Some(machine) = state.machine.clone() else {
        return;
    };
    if !state.running {
        return;
    }
    for event in bound_events(world, entity, &machine.machine) {
        state.runner.send(&event);
    }
    if state.instance.is_none() {
        state.instance = machine.program.as_ref().map(|p| p.instantiate());
    }
    let instance = state.instance.as_mut();
    let runner = &mut state.runner;
    let run = |world: &mut World, script: Option<&mut ScriptHost>| {
        let mut host = EntityHost {
            world,
            script,
            entity,
            machine: &machine,
            instance,
        };
        runner.tick(&machine.machine, &mut host, step);
    };
    if world.resource::<ScriptHost>().is_some() {
        world.resource_scope::<ScriptHost, _>(|world, script| run(world, Some(script)));
    } else {
        run(world, None);
    }
}

/// Gives an entity a state graph to run, replacing any it had. Whether the entity is alive.
pub fn start_state_machine(world: &mut World, entity: Entity, path: &str) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    match world.get_mut::<StateMachine>(entity) {
        Some(machine) => {
            machine.path = path.to_owned();
            machine.running = true;
            true
        }
        None => world.insert(entity, StateMachine::new(path, true)).is_ok(),
    }
}

/// Starts or stops stepping an entity's machine (it keeps its state). Whether it has one.
pub fn set_state_machine_running(world: &mut World, entity: Entity, running: bool) -> bool {
    match world.get_mut::<StateMachine>(entity) {
        Some(machine) => {
            machine.running = running;
            true
        }
        None => false,
    }
}

/// Queues an event for an entity's machine's next step. Whether it has one.
pub fn send_event(world: &mut World, entity: Entity, event: &str) -> bool {
    match world.get_mut::<StateMachine>(entity) {
        Some(machine) => {
            machine.runner.send(event);
            true
        }
        None => false,
    }
}

/// The state an entity's machine is in.
pub fn current_state(world: &World, entity: Entity) -> Option<String> {
    world
        .get::<StateMachine>(entity)
        .and_then(|m| m.current().map(str::to_owned))
}

/// An entity's machine's last changes, oldest first.
pub fn state_trace(world: &World, entity: Entity) -> Vec<StateChange> {
    world
        .get::<StateMachine>(entity)
        .map(|m| m.trace().cloned().collect())
        .unwrap_or_default()
}

/// The state every named entity's machine is in, by name: what the game report carries, only
/// for worlds that have machines.
pub fn report_states(world: &World) -> BTreeMap<String, String> {
    world
        .query_ref::<(&StateMachine, &ackee_scene::Name)>()
        .filter_map(|(m, name)| Some((name.0.clone(), m.current()?.to_owned())))
        .collect()
}
