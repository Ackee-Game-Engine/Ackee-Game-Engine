//! Stages, fixed-rate updates and system ordering.
//!
//! A frame runs the stages in order:
//!
//! 1. [`Stage::PreUpdate`]: input and per-frame setup.
//! 2. [`Stage::FixedUpdate`]: zero or more times, once per whole fixed step accumulated
//!    in the [`FixedTime`] resource (physics, `on_fixed_tick`).
//! 3. [`Stage::Update`]: gameplay at the frame rate.
//! 4. [`Stage::PostUpdate`]: transform propagation and anything that must see the final
//!    state of the frame.
//!
//! Rendering follows (the [`App`](crate::App) does it after running the schedule).
//!
//! # Order, and running side by side
//!
//! Within a stage, systems run in the order they were added unless a system names others it
//! must run [`before`](SystemSpec::before) or [`after`](SystemSpec::after). That order — the
//! **serial order** — is what the stage is defined by, whatever the thread count.
//!
//! A system built with [`system`] takes `&mut World` and can do anything, so the stage has to
//! run it alone. A system built with [`parallel_system`] declares what it touches
//! ([`SystemAccess`]) and gets a [`SystemWorld`], and the stage can then prove which systems
//! cannot see each other and run those together:
//!
//! - the serial order is worked out first, from `before` and `after` alone;
//! - then, walking that order, each system is put in the first **layer** after every earlier
//!   system it conflicts with (one writes what the other touches) and every system it must
//!   follow. Two systems in one layer therefore provably cannot see each other;
//! - the layers run in order; the systems within a layer run on the worker pool.
//!
//! An undeclared system conflicts with everything, so it is alone in its layer and the stage
//! is exactly what it was before this existed.
//!
//! Everything observable is the serial order's:
//!
//! - each system is assigned its change tick **before the stage starts**, in serial order, so
//!   `Added` and `Changed` never depend on which thread finished first;
//! - each parallel system queues commands into its own queue, and the stage merges them into
//!   the world's queue in serial order — before any exclusive system that follows them, and
//!   again at the end of the stage;
//! - the world's queued commands are applied at the end of every stage, as before.
//!
//! `ACKEE_THREADS=1` runs the same layers on the calling thread, in serial order.
//!
//! # Guarded resources
//!
//! A schedule can **guard** a resource ([`Schedule::guard_resource`]): the game schedule guards
//! the renderer, whose frame half a render thread draws with while the next frame's schedule
//! runs (Phase 23). An exclusive system still takes the whole world, but it may touch a guarded
//! resource only if it says so ([`SystemSpec::resource`], [`SystemSpec::resource_mut`]); in a
//! debug build, touching one it did not name panics with the system's name, rather than the
//! system finding the resource missing one day and quietly doing nothing. A declared system is
//! held to its declaration the same way already.

use std::any::TypeId;
use std::borrow::Cow;
use std::fmt;
use std::fmt::Write as _;

use ackee_core::{FixedTime, Time, tasks};
use ackee_ecs::{
    Access, CommandQueue, Entity, ExternalBody, ExternalSystems, ResourceGuard, Rule, Rules,
    SystemAccess, SystemWorld, Ticks, World,
};

/// A stage of the frame. See the [module docs](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    PreUpdate,
    FixedUpdate,
    Update,
    PostUpdate,
}

impl Stage {
    pub const ALL: [Stage; 4] = [
        Stage::PreUpdate,
        Stage::FixedUpdate,
        Stage::Update,
        Stage::PostUpdate,
    ];

    fn index(self) -> usize {
        self as usize
    }
}

type ExclusiveFn = Box<dyn FnMut(&mut World)>;
type ParallelFn = Box<dyn FnMut(&mut SystemWorld<'_>) + Send>;

/// What a system actually is: a closure over the whole world, or one over a declared view.
enum SystemBody {
    Exclusive(ExclusiveFn),
    Parallel(ParallelFn),
}

/// A system and where it goes within its stage.
pub struct SystemSpec {
    body: SystemBody,
    access: SystemAccess,
    label: Option<Cow<'static, str>>,
    before: Vec<Cow<'static, str>>,
    after: Vec<Cow<'static, str>>,
}

impl fmt::Debug for SystemSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemSpec")
            .field("label", &self.label)
            .field("before", &self.before)
            .field("after", &self.after)
            .field("exclusive", &self.access.is_exclusive())
            .finish_non_exhaustive()
    }
}

/// Wraps a system function so it can be labelled and ordered.
///
/// It takes the world whole, so it runs alone. Use [`parallel_system`] for one that can run
/// beside others.
pub fn system(run: impl FnMut(&mut World) + 'static) -> SystemSpec {
    SystemSpec {
        body: SystemBody::Exclusive(Box::new(run)),
        access: SystemAccess::new().exclusive(),
        label: None,
        before: Vec::new(),
        after: Vec::new(),
    }
}

/// A system that declares what it touches, and so can run beside systems that touch other
/// things.
///
/// ```
/// use ackee_engine::prelude::*;
/// use ackee_engine::schedule::parallel_system;
/// use ackee_ecs::{Component, SystemAccess};
///
/// struct Health(i32);
/// impl Component for Health {}
///
/// let regenerate = parallel_system(
///     SystemAccess::new().writes::<Health>(),
///     |world: &mut ackee_ecs::SystemWorld<'_>| {
///         for health in world.query::<&mut Health>() {
///             health.0 = (health.0 + 1).min(100);
///         }
///     },
/// )
/// .label("regenerate");
/// ```
///
/// In a debug build, reaching for anything the declaration does not name panics with the
/// system's label.
pub fn parallel_system(
    access: SystemAccess,
    run: impl FnMut(&mut SystemWorld<'_>) + Send + 'static,
) -> SystemSpec {
    SystemSpec {
        body: SystemBody::Parallel(Box::new(run)),
        access,
        label: None,
        before: Vec::new(),
        after: Vec::new(),
    }
}

impl SystemSpec {
    /// Names the system so others can order themselves around it (and in profiles).
    ///
    /// Two systems in a stage may not share a label.
    #[must_use]
    pub fn label(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Runs this system before the system labelled `label` (if it is in the same stage).
    #[must_use]
    pub fn before(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.before.push(label.into());
        self
    }

    /// Runs this system after the system labelled `label` (if it is in the same stage).
    #[must_use]
    pub fn after(mut self, label: impl Into<Cow<'static, str>>) -> Self {
        self.after.push(label.into());
        self
    }

    /// Says the system reads the resource `R`.
    ///
    /// A system built with [`system`] still takes the whole world and runs alone; what this
    /// changes is that it may touch `R` where the schedule guards it
    /// ([`Schedule::guard_resource`]), and that the schedule's description says it does.
    #[must_use]
    pub fn resource<R: Send + Sync + 'static>(mut self) -> Self {
        self.access = self.access.resource::<R>();
        self
    }

    /// Says the system writes the resource `R` (see [`resource`](Self::resource)).
    #[must_use]
    pub fn resource_mut<R: Send + Sync + 'static>(mut self) -> Self {
        self.access = self.access.resource_mut::<R>();
        self
    }
}

/// Anything that can be added as a system: a closure or a [`SystemSpec`].
pub trait IntoSystemSpec {
    fn into_system_spec(self) -> SystemSpec;
}

impl IntoSystemSpec for SystemSpec {
    fn into_system_spec(self) -> SystemSpec {
        self
    }
}

impl<F: FnMut(&mut World) + 'static> IntoSystemSpec for F {
    fn into_system_spec(self) -> SystemSpec {
        system(self)
    }
}

/// Everything about a system except the code, so the stage can read a layer's declarations
/// while it holds the layer's bodies mutably.
struct Entry {
    label: Option<Cow<'static, str>>,
    before: Vec<Cow<'static, str>>,
    after: Vec<Cow<'static, str>>,
    /// What the system said it touches.
    declared: SystemAccess,
    /// That declaration resolved against the world, once the stage has seen one.
    access: Access,
    /// Change tick at which the system last ran.
    last_run: u64,
    /// Change tick for this run, assigned before the stage starts.
    this_run: u64,
    /// What a parallel system queued, waiting to be merged in serial order.
    pending: CommandQueue,
    /// Name for profiles, diagnostics and the graph dump.
    display: String,
    /// The memory tag its allocations are counted under (Phase 47b).
    memory: &'static ackee_core::memory::Tag,
    /// What an exclusive system may touch of the guarded resources, made when it first runs
    /// and handed to the world around each run (debug builds).
    guard: Option<ResourceGuard>,
    /// Came from the world's [`ExternalSystems`] (a module's system, Phase 26), and goes when
    /// that changes.
    external: bool,
    /// Its rule entity (ADR 0156), once the schedule has made it. Unlabelled systems have none.
    rule: Option<Entity>,
    /// Whether its rule lets it run, read at the start of each stage.
    runs: bool,
    /// The system of the schedule's own it runs in place of (a module system's `replaces`).
    replaces: Option<String>,
}

#[derive(Default)]
struct StageSystems {
    entries: Vec<Entry>,
    /// The code, one per entry and indexed the same way.
    bodies: Vec<SystemBody>,
    /// Serial order: indices into `entries`, the order a single thread would run them in.
    order: Vec<usize>,
    /// Layers of indices, in serial order within each layer. Everything in one layer can run
    /// at the same time.
    layers: Vec<Vec<usize>>,
    dirty: bool,
}

impl StageSystems {
    /// Reads from each system's rule entity whether it runs this time (ADR 0156).
    fn read_rules(&mut self, world: &World) {
        for entry in &mut self.entries {
            entry.runs = entry
                .rule
                .and_then(|e| world.get::<Rule>(e))
                .is_none_or(Rule::runs);
        }
    }

    /// Works out the serial order from `before` and `after` only, then the layers from that
    /// order and the resolved accesses.
    fn sort(&mut self, stage: Stage, world: &mut World) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        for entry in &mut self.entries {
            entry.access = entry.declared.resolve(world);
            entry.guard = None;
        }
        self.reject_duplicate_labels(stage);

        let n = self.entries.len();
        let index_of = |label: &str| {
            self.entries
                .iter()
                .position(|e| e.label.as_deref() == Some(label))
        };
        // predecessors[b] lists the systems that must run before b.
        let mut predecessors = vec![Vec::new(); n];
        for (i, entry) in self.entries.iter().enumerate() {
            for label in &entry.before {
                match index_of(label) {
                    Some(j) => predecessors[j].push(i),
                    None => ackee_core::log::warn!(
                        ?stage,
                        system = entry.label.as_deref().unwrap_or("?"),
                        before = %label,
                        "ordering refers to a system that is not in this stage"
                    ),
                }
            }
            for label in &entry.after {
                match index_of(label) {
                    Some(j) => predecessors[i].push(j),
                    None => ackee_core::log::warn!(
                        ?stage,
                        system = entry.label.as_deref().unwrap_or("?"),
                        after = %label,
                        "ordering refers to a system that is not in this stage"
                    ),
                }
            }
        }
        // A system that replaces another takes its place: it follows what the other follows
        // and goes before what the other goes before.
        for (i, entry) in self.entries.iter().enumerate() {
            let Some(j) = entry.replaces.as_deref().and_then(index_of) else {
                continue;
            };
            let inherited = predecessors[j].clone();
            predecessors[i].push(j);
            predecessors[i].extend(inherited.into_iter().filter(|&p| p != i));
            for (k, p) in predecessors.iter_mut().enumerate() {
                if k != i && p.contains(&j) {
                    p.push(i);
                }
            }
        }
        for p in &mut predecessors {
            p.sort_unstable();
            p.dedup();
        }
        // Depth-first in insertion order: each system is placed right after the systems
        // it must follow, so unconstrained systems keep their relative order.
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            New,
            Visiting,
            Done,
        }
        fn visit(
            i: usize,
            predecessors: &[Vec<usize>],
            marks: &mut [Mark],
            order: &mut Vec<usize>,
            path: &mut Vec<usize>,
        ) -> Result<(), Vec<usize>> {
            match marks[i] {
                Mark::Done => return Ok(()),
                Mark::Visiting => {
                    let start = path.iter().position(|&p| p == i).unwrap_or(0);
                    return Err(path[start..].to_vec());
                }
                Mark::New => {}
            }
            marks[i] = Mark::Visiting;
            path.push(i);
            for &p in &predecessors[i] {
                visit(p, predecessors, marks, order, path)?;
            }
            path.pop();
            marks[i] = Mark::Done;
            order.push(i);
            Ok(())
        }
        let mut order = Vec::with_capacity(n);
        let mut marks = vec![Mark::New; n];
        for i in 0..n {
            if let Err(cycle) = visit(i, &predecessors, &mut marks, &mut order, &mut Vec::new()) {
                // A rule from a scene's file is data: a mistake in it must not end the game. It
                // loses its order, and the rest are placed again.
                let data_rule = cycle.iter().copied().find(|&i| {
                    self.entries[i]
                        .display
                        .starts_with(ackee_scene::rules_file::LABEL_PREFIX)
                        && self.entries[i].external
                });
                if let Some(i) = data_rule {
                    let entry = &mut self.entries[i];
                    ackee_core::log::error!(
                        ?stage,
                        rule = %entry.display,
                        "the rule's `before` and `after` go round in a circle; they are ignored"
                    );
                    entry.before.clear();
                    entry.after.clear();
                    self.dirty = true;
                    return self.sort(stage, world);
                }
                let names: Vec<_> = cycle
                    .iter()
                    .map(|&i| self.entries[i].display.as_str())
                    .collect();
                panic!("system ordering cycle in {stage:?} among {names:?}");
            }
        }
        self.order = order;
        self.build_layers(&predecessors);
    }

    /// Walks the serial order and puts each system in the first layer after everything earlier
    /// that it must follow or could see. Conflict edges are taken along the serial order, so
    /// they can never contradict `before` / `after` and never form a cycle.
    fn build_layers(&mut self, predecessors: &[Vec<usize>]) {
        let mut layer_of = vec![0usize; self.entries.len()];
        for position in 0..self.order.len() {
            let i = self.order[position];
            let mut layer = 0;
            for &j in &self.order[..position] {
                let blocks = predecessors[i].contains(&j)
                    || self.entries[i]
                        .access
                        .conflicts_with(&self.entries[j].access);
                if blocks {
                    layer = layer.max(layer_of[j] + 1);
                }
            }
            layer_of[i] = layer;
        }
        self.layers.clear();
        for &i in &self.order {
            let layer = layer_of[i];
            while self.layers.len() <= layer {
                self.layers.push(Vec::new());
            }
            self.layers[layer].push(i);
        }
    }

    fn reject_duplicate_labels(&self, stage: Stage) {
        for (i, entry) in self.entries.iter().enumerate() {
            let Some(label) = entry.label.as_deref() else {
                continue;
            };
            if let Some(other) = self.entries[i + 1..]
                .iter()
                .position(|e| e.label.as_deref() == Some(label))
            {
                panic!(
                    "two systems in {stage:?} are labelled {label:?} (added at {i} and {}); \
                     labels order systems around each other, so they have to be unique",
                    i + 1 + other
                );
            }
        }
    }

    fn run(&mut self, stage: Stage, world: &mut World, guarded: &[(TypeId, &'static str)]) {
        self.sort(stage, world);
        if self.entries.is_empty() {
            world.apply_commands();
            return;
        }

        // Every system's tick, assigned now in serial order, so what a system counts as a
        // change does not depend on when it happens to run.
        let base = world.change_tick();
        for (position, &i) in self.order.iter().enumerate() {
            self.entries[i].this_run = base + position as u64;
        }
        let after_stage = base + self.order.len() as u64;

        for layer in 0..self.layers.len() {
            self.run_layer(stage, layer, world, guarded);
        }

        self.merge_pending(world);
        world.set_change_tick(world.change_tick().max(after_stage));
        world.apply_commands();
    }

    fn run_layer(
        &mut self,
        stage: Stage,
        layer: usize,
        world: &mut World,
        guarded: &[(TypeId, &'static str)],
    ) {
        let indices = std::mem::take(&mut self.layers[layer]);
        // A system whose rule is off keeps its place, and its last run, but does not run.
        let running: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&i| self.entries[i].runs)
            .collect();
        match running.as_slice() {
            [] => {}
            &[i] if matches!(self.bodies[i], SystemBody::Exclusive(_)) => {
                // An exclusive system sees everything, including commands queued before it.
                self.merge_pending(world);
                let entry = &mut self.entries[i];
                let _scope = ackee_core::profile::is_enabled()
                    .then(|| ackee_core::profile::scope(entry.display.clone()));
                let _memory = entry.memory.enter();
                world.set_last_change_tick(entry.last_run);
                world.set_change_tick(entry.this_run);
                // In a debug build the world holds the system to what it said of the guarded
                // resources while it runs.
                #[cfg(debug_assertions)]
                let outer = {
                    let guard = entry.guard.take().unwrap_or_else(|| ResourceGuard {
                        system: entry.display.clone(),
                        guarded: guarded.to_vec(),
                        // A module's main-thread system has the whole engine API, so it may
                        // reach every guarded resource, as the scripts' own systems may.
                        declared: guarded
                            .iter()
                            .map(|(id, _)| *id)
                            .filter(|id| entry.external || entry.declared.declares_resource(*id))
                            .collect(),
                    });
                    world.set_resource_guard(Some(guard))
                };
                #[cfg(not(debug_assertions))]
                let _ = guarded;
                match &mut self.bodies[i] {
                    SystemBody::Exclusive(run) => run(world),
                    SystemBody::Parallel(_) => unreachable!("matched as exclusive"),
                }
                #[cfg(debug_assertions)]
                {
                    entry.guard = world.set_resource_guard(outer);
                }
                entry.last_run = entry.this_run;
            }
            _ => self.run_parallel_layer(stage, &running, world),
        }
        self.layers[layer] = indices;
    }

    #[expect(
        unsafe_code,
        reason = "a parallel layer's systems get disjoint views of the world"
    )]
    fn run_parallel_layer(&mut self, stage: Stage, indices: &[usize], world: &mut World) {
        let tags: Vec<&'static ackee_core::memory::Tag> =
            indices.iter().map(|&i| self.entries[i].memory).collect();
        let views: Vec<(&Access, &str, Ticks)> = indices
            .iter()
            .map(|&i| {
                let entry = &self.entries[i];
                debug_assert!(
                    !entry.access.is_exclusive(),
                    "an exclusive system shares a layer in {stage:?}"
                );
                (
                    &entry.access,
                    entry.display.as_str(),
                    Ticks {
                        last_run: entry.last_run,
                        this_run: entry.this_run,
                    },
                )
            })
            .collect();
        // SAFETY: the layers are built so that no two systems in one layer conflict, and a
        // parallel system reaches the world only through its view (spawns and despawns go
        // through its command queue), so the world's structure does not change here.
        let mut views = unsafe { world.system_views(views) };

        // In `indices`' order, the views' order: a layer's indices need not be sorted (a
        // replacing system sits where the rule it replaces did).
        let mut slots: Vec<Option<&mut SystemBody>> = self.bodies.iter_mut().map(Some).collect();
        let mut bodies: Vec<&mut ParallelFn> = indices
            .iter()
            .filter_map(|&i| match slots[i].take()? {
                SystemBody::Parallel(run) => Some(run),
                SystemBody::Exclusive(_) => None,
            })
            .collect();
        debug_assert_eq!(bodies.len(), views.len());

        tasks::scope(|scope| {
            for ((body, view), tag) in bodies.iter_mut().zip(views.iter_mut()).zip(&tags) {
                scope.spawn(move || {
                    let _scope = ackee_core::profile::is_enabled()
                        .then(|| ackee_core::profile::scope(view.label().to_owned()));
                    let _memory = tag.enter();
                    body(view);
                });
            }
        });

        // Take the queues while the views are alive, then let them go before the world is
        // touched again. They are merged in serial order by `merge_pending`.
        let queues: Vec<CommandQueue> = views.iter_mut().map(SystemWorld::take_commands).collect();
        drop(views);
        for (&i, queue) in indices.iter().zip(queues) {
            self.entries[i].pending = queue;
            self.entries[i].last_run = self.entries[i].this_run;
        }
    }

    /// Appends every queue a parallel system filled to the world's, in serial order.
    fn merge_pending(&mut self, world: &mut World) {
        for &i in &self.order {
            if !self.entries[i].pending.is_empty() {
                let mut queue = std::mem::take(&mut self.entries[i].pending);
                world.commands().append(&mut queue);
            }
        }
    }
}

/// A rule as [`Schedule::rule_list`] gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleInfo {
    pub name: String,
    pub stage: Stage,
    /// The module it came from; none for the engine's own.
    pub module: Option<String>,
    /// The module system that replaces it.
    pub replaced_by: Option<String>,
}

/// The systems of an app, grouped by stage.
#[derive(Default)]
pub struct Schedule {
    stages: [StageSystems; 4],
    /// The resources an exclusive system has to name before it touches them.
    guarded: Vec<(TypeId, &'static str)>,
    /// The [`ExternalSystems`] version the stages hold the systems of.
    external_version: u64,
    /// Whether the schedule's own labels went to the world's [`ExternalSystems`].
    labels_published: bool,
    /// Whether the rule entities have to be brought up to date with the systems (ADR 0156).
    rules_dirty: bool,
}

impl fmt::Debug for Schedule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Schedule");
        for stage in Stage::ALL {
            s.field(
                &format!("{stage:?}"),
                &self.stages[stage.index()].entries.len(),
            );
        }
        s.finish()
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    /// Guards the resource `R`: an exclusive system that touches it without saying so
    /// ([`SystemSpec::resource`], [`SystemSpec::resource_mut`]) panics in a debug build, naming
    /// itself (see the [module docs](self#guarded-resources)). A declared system is held to
    /// its declaration whether or not `R` is guarded.
    pub fn guard_resource<R: Send + Sync + 'static>(&mut self) -> &mut Self {
        let id = TypeId::of::<R>();
        if !self.guarded.iter().any(|(guarded, _)| *guarded == id) {
            self.guarded.push((id, std::any::type_name::<R>()));
            for systems in &mut self.stages {
                systems.dirty = true;
            }
        }
        self
    }

    /// Adds a system to a stage.
    pub fn add_system(&mut self, stage: Stage, system: impl IntoSystemSpec) -> &mut Self {
        let systems = &mut self.stages[stage.index()];
        let spec = system.into_system_spec();
        let display = match &spec.label {
            Some(label) => label.to_string(),
            None => format!("{stage:?} system {}", systems.entries.len()),
        };
        let memory = crate::memory_report::subsystem_tag(&display);
        systems.entries.push(Entry {
            label: spec.label,
            before: spec.before,
            after: spec.after,
            declared: spec.access,
            access: Access::exclusive(),
            last_run: 0,
            this_run: 0,
            pending: CommandQueue::default(),
            display,
            memory,
            guard: None,
            external: false,
            rule: None,
            runs: true,
            replaces: None,
        });
        systems.bodies.push(spec.body);
        systems.dirty = true;
        self.rules_dirty = true;
        self
    }

    /// Takes in the world's [`ExternalSystems`] (Phase 26's module systems) if they changed since
    /// the last stage: the old ones go, the new ones are added in the order given, keeping the
    /// tick each last ran at when its label returns, and the stages are sorted again. Also
    /// tells the resource the schedule's own labels, the first time, so a module's ordering
    /// can be checked against them.
    /// Tells the world's [`ExternalSystems`] (inserting it if missing) every label the schedule
    /// has of its own, by stage, so a module loading now can have its systems' ordering checked
    /// against them. The app does this before it loads a module.
    pub fn publish_labels(&mut self, world: &mut World) {
        if world.resource::<ExternalSystems>().is_none() {
            world.insert_resource(ExternalSystems::default());
        }
        self.labels_published = false;
        self.sync_external(world);
    }

    fn sync_external(&mut self, world: &mut World) {
        self.sync_modules(world);
        if self.rules_dirty {
            self.sync_rules(world);
        }
    }

    fn sync_modules(&mut self, world: &mut World) {
        let Some(external) = world.resource_mut::<ExternalSystems>() else {
            return;
        };
        if !self.labels_published {
            for stage in Stage::ALL {
                let labels = self.stages[stage.index()]
                    .entries
                    .iter()
                    .filter(|e| !e.external)
                    .filter_map(|e| e.label.as_deref().map(str::to_owned))
                    .collect();
                external.set_labels(stage.index(), labels);
            }
            self.labels_published = true;
        }
        if external.version() == self.external_version {
            return;
        }
        self.external_version = external.version();
        let systems = external.systems().to_vec();
        self.rules_dirty = true;
        for stage in Stage::ALL {
            let stage_systems = &mut self.stages[stage.index()];
            let mut last_runs = std::collections::HashMap::new();
            // A reloaded system keeps its rule entity, and so whether it is switched on.
            let mut rules = std::collections::HashMap::new();
            let mut index = 0;
            while index < stage_systems.entries.len() {
                if stage_systems.entries[index].external {
                    let entry = stage_systems.entries.remove(index);
                    stage_systems.bodies.remove(index);
                    if let Some(label) = entry.label {
                        last_runs.insert(label.to_string(), entry.last_run);
                        if let Some(rule) = entry.rule {
                            rules.insert(label.to_string(), rule);
                        }
                    }
                } else {
                    index += 1;
                }
            }
            let own_labels: Vec<String> = stage_systems
                .entries
                .iter()
                .filter_map(|e| e.label.as_deref().map(str::to_owned))
                .collect();
            // Where systems that nothing orders go: straight after the system they follow by
            // default (the stage's behaviours), in the order given, so they run where the
            // behaviours' callbacks run (before physics in a fixed step) rather than at the
            // stage's end; the serial order keeps insertion order wherever it is free to.
            let mut inserted_after: std::collections::HashMap<String, usize> = Default::default();
            for system in systems.iter().filter(|s| s.stage == stage.index()) {
                let mut after = system.after.clone();
                let mut place = None;
                if let Some(target) = &system.replaces {
                    // In the replaced system's place: after it (it no longer runs, but keeps its
                    // place in the order) and, through `sort`, before whatever follows it.
                    after.push(target.clone());
                    place = stage_systems
                        .entries
                        .iter()
                        .position(|e| e.label.as_deref() == Some(target.as_str()))
                        .map(|at| at + 1);
                } else if system.before.is_empty() && system.after.is_empty() {
                    for label in system
                        .default_after
                        .iter()
                        .filter(|l| own_labels.contains(l))
                    {
                        after.push(label.clone());
                        if place.is_none()
                            && let Some(at) = stage_systems
                                .entries
                                .iter()
                                .position(|e| e.label.as_deref() == Some(label.as_str()))
                        {
                            let count = inserted_after.entry(label.clone()).or_insert(0);
                            place = Some(at + 1 + *count);
                            *count += 1;
                        }
                    }
                }
                let (declared, body) = match &system.body {
                    ExternalBody::Exclusive(run) => {
                        let run = run.clone();
                        (
                            SystemAccess::new().exclusive(),
                            SystemBody::Exclusive(Box::new(move |world: &mut World| run(world))),
                        )
                    }
                    ExternalBody::Parallel(run) => {
                        let run = run.clone();
                        (
                            SystemAccess::from_access(system.access.clone(), system.names.clone()),
                            SystemBody::Parallel(Box::new(move |view: &mut SystemWorld<'_>| {
                                run(view)
                            })),
                        )
                    }
                };
                // Before the physics step means before the velocities go into it too, or a
                // `Velocity` written there would wait for the next step (ADR 0157).
                let mut before = system.before.clone();
                let velocity_in = crate::engine_data::labels::VELOCITY_IN;
                if before.iter().any(|l| l == crate::game::labels::PHYSICS)
                    && own_labels.iter().any(|l| l == velocity_in)
                    && !before.iter().chain(&after).any(|l| l == velocity_in)
                {
                    before.push(velocity_in.to_owned());
                }
                let memory = crate::memory_report::subsystem_tag(&system.label);
                let entry = Entry {
                    label: Some(Cow::Owned(system.label.clone())),
                    before: before.into_iter().map(Cow::Owned).collect(),
                    after: after.into_iter().map(Cow::Owned).collect(),
                    declared,
                    access: Access::exclusive(),
                    last_run: last_runs.get(&system.label).copied().unwrap_or(0),
                    this_run: 0,
                    pending: CommandQueue::default(),
                    display: system.label.clone(),
                    memory,
                    guard: None,
                    external: true,
                    rule: rules.remove(&system.label),
                    runs: true,
                    replaces: system.replaces.clone(),
                };
                match place {
                    Some(at) => {
                        stage_systems.entries.insert(at, entry);
                        stage_systems.bodies.insert(at, body);
                    }
                    None => {
                        stage_systems.entries.push(entry);
                        stage_systems.bodies.push(body);
                    }
                }
            }
            stage_systems.dirty = true;
        }
    }

    /// Brings the rule entities (ADR 0156) up to date with the systems: makes one for each
    /// labelled system that has none, marks the systems replaced by a module's, despawns the
    /// rules of systems that went, and gives the world's [`Rules`] the new table.
    fn sync_rules(&mut self, world: &mut World) {
        self.rules_dirty = false;
        if world.resource::<Rules>().is_none() {
            world.insert_resource(Rules::default());
        }
        let old: Vec<Entity> = world
            .resource::<Rules>()
            .map(|r| r.iter().map(|(_, e)| e).collect())
            .unwrap_or_default();
        let mut order = Vec::new();
        for stage in Stage::ALL {
            let systems = &mut self.stages[stage.index()];
            let replaced: std::collections::HashMap<String, String> = systems
                .entries
                .iter()
                .filter_map(|e| Some((e.replaces.clone()?, e.label.as_deref()?.to_owned())))
                .collect();
            for entry in &mut systems.entries {
                let Some(label) = entry.label.as_deref() else {
                    continue;
                };
                if order
                    .iter()
                    .any(|(name, _): &(String, Entity)| name == label)
                {
                    // The same label in an earlier stage has the rule; labels are unique only
                    // within a stage.
                    ackee_core::log::warn!(
                        ?stage,
                        rule = label,
                        "two stages have a system of this name; only the first is a rule"
                    );
                    entry.rule = None;
                    continue;
                }
                let replaced_by = replaced.get(label).cloned();
                let alive = entry
                    .rule
                    .is_some_and(|e| world.is_alive(e) && world.get::<Rule>(e).is_some());
                let entity = match (alive, entry.rule) {
                    (true, Some(entity)) => {
                        let rule = world.get::<Rule>(entity).expect("checked alive");
                        if rule.replaced_by != replaced_by {
                            let rule = world.get_mut::<Rule>(entity).expect("checked alive");
                            rule.replaced_by = replaced_by;
                        }
                        entity
                    }
                    _ => {
                        let enabled = !world
                            .resource::<Rules>()
                            .is_some_and(|r| r.starts_off(label));
                        let module = entry
                            .external
                            .then(|| label.split_once('.').map(|(m, _)| m.to_owned()))
                            .flatten();
                        world.spawn_bundle((Rule {
                            name: label.to_owned(),
                            stage: stage.index(),
                            module,
                            enabled,
                            replaced_by,
                        },))
                    }
                };
                entry.rule = Some(entity);
                order.push((label.to_owned(), entity));
            }
        }
        for entity in old {
            if !order.iter().any(|(_, e)| *e == entity) && world.is_alive(entity) {
                world.despawn(entity);
            }
        }
        if let Some(rules) = world.resource_mut::<Rules>() {
            rules.set_order(order);
            for name in rules.take_unknown_presets() {
                ackee_core::log::warn!(
                    rule = %name,
                    "no system is called this, so switching it off does nothing; \
                     MCP's scene.rules lists the rules"
                );
            }
        }
    }

    /// Every rule the schedule has (ADR 0156), stage by stage, as it would make them: for a
    /// schedule that is described but not run, such as the editor's while it edits, which makes
    /// no rule entities. A label in two stages is a rule in the first only.
    pub fn rule_list(&mut self, world: &mut World) -> Vec<RuleInfo> {
        self.sync_modules(world);
        let mut out: Vec<RuleInfo> = Vec::new();
        for stage in Stage::ALL {
            let entries = &self.stages[stage.index()].entries;
            for entry in entries {
                let Some(label) = entry.label.as_deref() else {
                    continue;
                };
                if out.iter().any(|r| r.name == label) {
                    continue;
                }
                out.push(RuleInfo {
                    name: label.to_owned(),
                    stage,
                    module: entry
                        .external
                        .then(|| label.split_once('.').map(|(m, _)| m.to_owned()))
                        .flatten(),
                    replaced_by: entries
                        .iter()
                        .find(|e| e.replaces.as_deref() == Some(label))
                        .and_then(|e| e.label.as_deref().map(str::to_owned)),
                });
            }
        }
        out
    }

    /// Number of systems in a stage.
    pub fn system_count(&self, stage: Stage) -> usize {
        self.stages[stage.index()].entries.len()
    }

    /// The stage's layers: the systems that run at the same time, in the order the layers run,
    /// and in serial order within each layer.
    ///
    /// Needs the world the stage will run against, because a declaration resolves to component
    /// ids that are that world's.
    pub fn run_order(&mut self, stage: Stage, world: &mut World) -> Vec<Vec<String>> {
        self.sync_modules(world);
        let systems = &mut self.stages[stage.index()];
        systems.sort(stage, world);
        systems
            .layers
            .iter()
            .map(|layer| {
                layer
                    .iter()
                    .map(|&i| systems.entries[i].display.clone())
                    .collect()
            })
            .collect()
    }

    /// The serial order of a stage: the order a single thread runs its systems in, which is
    /// also the order their commands are merged in.
    pub fn serial_order(&mut self, stage: Stage, world: &mut World) -> Vec<String> {
        self.sync_modules(world);
        let systems = &mut self.stages[stage.index()];
        systems.sort(stage, world);
        systems
            .order
            .iter()
            .map(|&i| systems.entries[i].display.clone())
            .collect()
    }

    /// The whole schedule as text: every stage, its layers, and what each system declared.
    /// The book's "Threads" chapter is generated from this.
    pub fn describe(&mut self, world: &mut World) -> String {
        self.sync_modules(world);
        let mut out = String::new();
        for stage in Stage::ALL {
            let _ = writeln!(out, "{stage:?}");
            let systems = &mut self.stages[stage.index()];
            systems.sort(stage, world);
            if systems.entries.is_empty() {
                let _ = writeln!(out, "  (no systems)");
                continue;
            }
            for (layer, indices) in systems.layers.iter().enumerate() {
                let _ = writeln!(out, "  layer {layer}");
                for &i in indices {
                    let entry = &systems.entries[i];
                    let declared = if entry.access.is_exclusive() {
                        // What an exclusive system said it touches is the guarded resources
                        // it may reach.
                        let names = entry.declared.names();
                        match names.is_empty() {
                            true => "exclusive".to_owned(),
                            false => format!("exclusive; {}", names.join(", ")),
                        }
                    } else {
                        let mut names = entry.declared.names();
                        if entry.access.uses_commands() {
                            names.push("commands".to_owned());
                        }
                        names.join(", ")
                    };
                    let state = match entry.rule.and_then(|e| world.get::<Rule>(e)) {
                        Some(rule) if rule.replaced_by.is_some() => " (replaced)",
                        Some(rule) if !rule.enabled => " (off)",
                        _ => "",
                    };
                    let _ = writeln!(out, "    {}{state} [{declared}]", entry.display);
                }
            }
        }
        out
    }

    /// Runs one stage once.
    pub fn run_stage(&mut self, stage: Stage, world: &mut World) {
        self.sync_external(world);
        let systems = &mut self.stages[stage.index()];
        systems.read_rules(world);
        systems.run(stage, world, &self.guarded);
    }

    /// Runs a frame: pre-update, as many fixed updates as the frame's time allows,
    /// update and post-update. [`Time`] must already be advanced for this frame.
    ///
    /// Inserts a default [`FixedTime`] (60 Hz) if the world has none.
    pub fn run(&mut self, world: &mut World) {
        world.advance_event_frame();
        self.run_stage(Stage::PreUpdate, world);

        let delta = world
            .resource::<Time>()
            .map_or_else(Default::default, Time::delta);
        if world.resource::<FixedTime>().is_none() {
            world.insert_resource(FixedTime::default());
        }
        let steps = world
            .resource_mut::<FixedTime>()
            .expect("inserted above")
            .advance(delta);
        for _ in 0..steps {
            world
                .resource_mut::<FixedTime>()
                .expect("inserted above")
                .begin_step();
            self.run_stage(Stage::FixedUpdate, world);
            world.advance_event_fixed_step();
        }

        self.run_stage(Stage::Update, world);
        self.run_stage(Stage::PostUpdate, world);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_ecs::{Changed, Component, Entity};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    type Log = Arc<Mutex<Vec<String>>>;

    fn log_system(log: &Log, name: &'static str) -> SystemSpec {
        let log = log.clone();
        system(move |_| log.lock().unwrap().push(name.to_owned())).label(name)
    }

    fn read(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    struct Guarded;

    /// Phase 23: an exclusive system that touches a guarded resource it did not name panics
    /// with its own name -- even where the resource is missing, which is when the system would
    /// otherwise have skipped its work in silence.
    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "system `sneaky` touches resource")]
    fn an_undeclared_touch_of_a_guarded_resource_panics_naming_the_system() {
        let mut schedule = Schedule::new();
        schedule.guard_resource::<Guarded>().add_system(
            Stage::Update,
            system(|world: &mut World| {
                let _ = world.resource::<Guarded>();
            })
            .label("sneaky"),
        );
        schedule.run_stage(Stage::Update, &mut World::new());
    }

    #[test]
    fn a_declared_touch_of_a_guarded_resource_runs_and_asking_is_free() {
        let seen: Log = Arc::default();
        let mut schedule = Schedule::new();
        schedule.guard_resource::<Guarded>();
        let (declared, asks) = (seen.clone(), seen.clone());
        schedule
            .add_system(
                Stage::Update,
                system(move |world: &mut World| {
                    if world.resource_mut::<Guarded>().is_some() {
                        declared.lock().unwrap().push("declared".into());
                    }
                })
                .label("declared")
                .resource_mut::<Guarded>(),
            )
            .add_system(
                Stage::Update,
                system(move |world: &mut World| {
                    // Whether it is there touches nothing.
                    if world.contains_resource::<Guarded>() {
                        asks.lock().unwrap().push("asked".into());
                    }
                })
                .label("asks"),
            );
        let mut world = World::new();
        world.insert_resource(Guarded);
        schedule.run_stage(Stage::Update, &mut world);
        // Outside a system nothing is guarded.
        assert!(world.resource::<Guarded>().is_some());
        assert_eq!(read(&seen), ["declared", "asked"]);
        let text = schedule.describe(&mut world);
        assert!(text.contains("declared [exclusive; "), "{text}");
        assert!(text.contains("asks [exclusive]"), "{text}");
    }

    /// A module's system as the world's `ExternalSystems` carries it, logging its name.
    fn external(log: &Log, label: &str, replaces: Option<&str>) -> ackee_ecs::ExternalSystem {
        let log = log.clone();
        let name = label.to_owned();
        ackee_ecs::ExternalSystem {
            label: label.to_owned(),
            stage: Stage::Update.index(),
            before: Vec::new(),
            after: Vec::new(),
            default_after: Vec::new(),
            replaces: replaces.map(str::to_owned),
            access: Access::exclusive(),
            names: Vec::new(),
            body: ExternalBody::Exclusive(Arc::new(move |_: &mut World| {
                log.lock().unwrap().push(name.clone());
            })),
        }
    }

    fn rules_world() -> World {
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(ExternalSystems::default());
        world
    }

    #[test]
    fn a_module_system_before_physics_goes_before_the_velocities() {
        use crate::engine_data::labels::VELOCITY_IN;
        let log: Log = Arc::default();
        let mut schedule = Schedule::new();
        schedule.add_system(Stage::Update, log_system(&log, VELOCITY_IN));
        schedule.add_system(Stage::Update, log_system(&log, "physics"));
        let mut world = rules_world();
        let mut push = external(&log, "game.push", None);
        push.before.push("physics".into());
        world
            .resource_mut::<ExternalSystems>()
            .unwrap()
            .set(vec![push]);
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(read(&log), ["game.push", VELOCITY_IN, "physics"]);
    }

    #[test]
    fn a_rule_switched_off_keeps_its_place_and_runs_again_when_on() {
        let log: Log = Arc::default();
        let mut schedule = Schedule::new();
        for name in ["input", "physics", "water"] {
            schedule.add_system(Stage::Update, log_system(&log, name));
        }
        let mut world = rules_world();
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(read(&log), ["input", "physics", "water"]);
        // Every labelled system is a rule entity.
        let rules: Vec<String> = world
            .resource::<Rules>()
            .unwrap()
            .iter()
            .map(|(n, _)| n.to_owned())
            .collect();
        assert_eq!(rules, ["input", "physics", "water"]);
        let entity = world
            .resource::<Rules>()
            .unwrap()
            .entity("physics")
            .unwrap();
        assert_eq!(
            world.get::<Rule>(entity).unwrap().stage,
            Stage::Update.index()
        );

        log.lock().unwrap().clear();
        ackee_ecs::set_rule_enabled(&mut world, "physics", false).unwrap();
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(read(&log), ["input", "water"]);
        assert!(schedule.describe(&mut world).contains("physics (off)"));

        // Editing the component is the same switch.
        log.lock().unwrap().clear();
        world.get_mut::<Rule>(entity).unwrap().enabled = true;
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(read(&log), ["input", "physics", "water"]);
    }

    #[test]
    fn a_module_system_replaces_an_engine_rule_in_its_place_until_it_goes() {
        let log: Log = Arc::default();
        let mut schedule = Schedule::new();
        for name in ["input", "physics", "water"] {
            schedule.add_system(Stage::Update, log_system(&log, name));
        }
        let mut world = rules_world();
        world
            .resource_mut::<ExternalSystems>()
            .unwrap()
            .set(vec![external(&log, "game.physics", Some("physics"))]);
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(read(&log), ["input", "game.physics", "water"]);
        assert_eq!(
            ackee_ecs::rule_state(&world, "physics"),
            Some(ackee_ecs::RuleState::Replaced)
        );
        assert!(ackee_ecs::set_rule_enabled(&mut world, "physics", true).is_err());
        let module = world
            .resource::<Rules>()
            .unwrap()
            .entity("game.physics")
            .and_then(|e| world.get::<Rule>(e))
            .and_then(|r| r.module.clone());
        assert_eq!(module.as_deref(), Some("game"));

        // The module goes: its rule goes and the engine's runs again.
        log.lock().unwrap().clear();
        world
            .resource_mut::<ExternalSystems>()
            .unwrap()
            .set(Vec::new());
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(read(&log), ["input", "physics", "water"]);
        assert_eq!(
            ackee_ecs::rule_state(&world, "physics"),
            Some(ackee_ecs::RuleState::On)
        );
        assert!(
            world
                .resource::<Rules>()
                .unwrap()
                .entity("game.physics")
                .is_none()
        );
    }

    #[test]
    fn a_reloaded_module_system_keeps_its_rule_and_its_switch() {
        let log: Log = Arc::default();
        let mut schedule = Schedule::new();
        let mut world = rules_world();
        world
            .resource_mut::<ExternalSystems>()
            .unwrap()
            .set(vec![external(&log, "game.steer", None)]);
        schedule.run_stage(Stage::Update, &mut world);
        let before = world.resource::<Rules>().unwrap().entity("game.steer");
        ackee_ecs::set_rule_enabled(&mut world, "game.steer", false).unwrap();
        // A hot reload hands the schedule the same system again.
        world
            .resource_mut::<ExternalSystems>()
            .unwrap()
            .set(vec![external(&log, "game.steer", None)]);
        log.lock().unwrap().clear();
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(
            world.resource::<Rules>().unwrap().entity("game.steer"),
            before
        );
        assert!(read(&log).is_empty(), "still off");
    }

    #[test]
    fn systems_keep_insertion_order_unless_constrained() {
        let log: Log = Arc::default();
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::Update, log_system(&log, "a"))
            .add_system(Stage::Update, log_system(&log, "b"))
            .add_system(Stage::Update, log_system(&log, "c").before("a"))
            .add_system(Stage::Update, log_system(&log, "d").after("b"))
            .add_system(Stage::Update, log_system(&log, "e"))
            .add_system(Stage::PreUpdate, log_system(&log, "pre"))
            .add_system(Stage::PostUpdate, log_system(&log, "post"));
        let mut world = World::new();
        world.insert_resource(Time::default());
        schedule.run(&mut world);
        assert_eq!(read(&log), ["pre", "c", "a", "b", "d", "e", "post"]);
    }

    #[test]
    #[should_panic(expected = "cycle")]
    fn ordering_cycles_panic() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::Update, system(|_| {}).label("a").after("b"))
            .add_system(Stage::Update, system(|_| {}).label("b").after("a"));
        schedule.run_order(Stage::Update, &mut World::new());
    }

    #[test]
    #[should_panic(expected = "labelled \"twice\"")]
    fn duplicate_labels_are_rejected() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::Update, system(|_| {}).label("twice"))
            .add_system(Stage::Update, system(|_| {}).label("twice"));
        schedule.run_order(Stage::Update, &mut World::new());
    }

    #[test]
    fn fixed_update_runs_once_per_accumulated_step() {
        let steps: Arc<Mutex<Vec<u64>>> = Arc::default();
        let mut schedule = Schedule::new();
        let s = steps.clone();
        schedule.add_system(Stage::FixedUpdate, move |world: &mut World| {
            s.lock()
                .unwrap()
                .push(world.resource::<FixedTime>().unwrap().tick());
        });
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(FixedTime::new(Duration::from_millis(10)));
        for delta in [25, 5, 3, 40] {
            world
                .resource_mut::<Time>()
                .unwrap()
                .update_with_delta(Duration::from_millis(delta));
            schedule.run(&mut world);
        }
        // 25 ms -> 2 steps (5 left), +5 -> 1 (0 left), +3 -> 0, +40 -> 4.
        assert_eq!(*steps.lock().unwrap(), [1, 2, 3, 4, 5, 6, 7]);
    }

    struct Counter(u32);
    impl Component for Counter {}
    struct Marker;
    impl Component for Marker {}
    struct Left(u32);
    impl Component for Left {}
    struct Right(u32);
    impl Component for Right {}

    #[test]
    fn each_system_sees_changes_since_its_own_last_run() {
        let seen: Arc<Mutex<Vec<usize>>> = Arc::default();
        let mut schedule = Schedule::new();
        let s = seen.clone();
        schedule
            .add_system(Stage::Update, |world: &mut World| {
                if world.resource::<Time>().unwrap().frame() % 2 == 1 {
                    for c in world.query::<&mut Counter>() {
                        c.0 += 1;
                    }
                }
            })
            .add_system(Stage::Update, move |world: &mut World| {
                s.lock().unwrap().push(
                    world
                        .query_ref_filtered::<Entity, Changed<Counter>>()
                        .count(),
                );
            });
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.spawn_bundle(Counter(0));
        for _ in 0..4 {
            world
                .resource_mut::<Time>()
                .unwrap()
                .update_with_delta(Duration::from_millis(16));
            schedule.run(&mut world);
        }
        // Frame 1: spawned + changed; 2: nothing; 3: changed; 4: nothing.
        assert_eq!(*seen.lock().unwrap(), [1, 0, 1, 0]);
    }

    #[test]
    fn commands_apply_at_the_end_of_each_stage() {
        let counts: Arc<Mutex<Vec<usize>>> = Arc::default();
        let c1 = counts.clone();
        let c2 = counts.clone();
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::Update, |world: &mut World| {
                world.commands().spawn_bundle(Marker);
            })
            .add_system(Stage::Update, move |world: &mut World| {
                c1.lock()
                    .unwrap()
                    .push(world.query_ref::<(Entity, &Marker)>().count());
            })
            .add_system(Stage::PostUpdate, move |world: &mut World| {
                c2.lock()
                    .unwrap()
                    .push(world.query_ref::<(Entity, &Marker)>().count());
            });
        let mut world = World::new();
        world.insert_resource(Time::default());
        schedule.run(&mut world);
        assert_eq!(*counts.lock().unwrap(), [0, 1]);
    }

    // ----- Parallel stages -----------------------------------------------------------

    fn spawn_pairs(world: &mut World, count: u32) {
        for i in 0..count {
            world.spawn_bundle((Left(i), Right(i)));
        }
    }

    /// A layer whose systems sit out of insertion order (one ordered before an earlier one)
    /// still runs each with its own view: each body writes only what it declared.
    #[test]
    fn a_layer_out_of_insertion_order_runs_each_system_with_its_own_view() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Left>(), |view| {
                    for left in view.query::<&mut Left>() {
                        left.0 += 1;
                    }
                })
                .label("left"),
            )
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Right>(), |view| {
                    for right in view.query::<&mut Right>() {
                        right.0 += 10;
                    }
                })
                .label("right"),
            )
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().reads::<Left>(), |view| {
                    assert_eq!(view.query::<&Left>().count(), 2);
                })
                .label("reads left first")
                .before("left"),
            );
        let mut world = World::new();
        world.insert_resource(Time::default());
        spawn_pairs(&mut world, 2);
        let layers = schedule.run_order(Stage::Update, &mut world);
        assert_eq!(layers[0].len(), 2, "{layers:?}");
        assert_eq!(layers[0][0], "reads left first", "{layers:?}");
        schedule.run(&mut world);
        let left: Vec<u32> = world.query_ref::<&Left>().map(|l| l.0).collect();
        let right: Vec<u32> = world.query_ref::<&Right>().map(|r| r.0).collect();
        assert_eq!(left, [1, 2]);
        assert_eq!(right, [10, 11]);
    }

    #[test]
    fn systems_that_touch_different_things_share_a_layer() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Left>(), |view| {
                    for left in view.query::<&mut Left>() {
                        left.0 += 1;
                    }
                })
                .label("left"),
            )
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Right>(), |view| {
                    for right in view.query::<&mut Right>() {
                        right.0 += 10;
                    }
                })
                .label("right"),
            )
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().reads::<Left>(), |_view| {})
                    .label("reads left"),
            );

        let mut world = World::new();
        world.insert_resource(Time::default());
        spawn_pairs(&mut world, 4);

        // "left" writes Left, so "reads left" has to follow it; "right" sees neither.
        let layers = schedule.run_order(Stage::Update, &mut world);
        assert_eq!(layers, vec![vec!["left", "right"], vec!["reads left"]]);

        schedule.run(&mut world);
        let left: Vec<u32> = world.query_ref::<&Left>().map(|l| l.0).collect();
        let right: Vec<u32> = world.query_ref::<&Right>().map(|r| r.0).collect();
        assert_eq!(left, [1, 2, 3, 4]);
        assert_eq!(right, [10, 11, 12, 13]);
    }

    #[test]
    fn an_undeclared_system_is_a_barrier() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Left>(), |_| {}).label("left"),
            )
            .add_system(Stage::Update, system(|_| {}).label("everything"))
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Right>(), |_| {}).label("right"),
            );
        let mut world = World::new();
        let layers = schedule.run_order(Stage::Update, &mut world);
        assert_eq!(
            layers,
            vec![vec!["left"], vec!["everything"], vec!["right"]],
            "an exclusive system is alone in its layer"
        );
    }

    #[test]
    fn conflicting_systems_never_overlap_and_independent_ones_do() {
        // Each system records how many of its peers were inside it at the same time.
        let inside = Arc::new(AtomicU32::new(0));
        let overlap = Arc::new(AtomicU32::new(0));

        let make = |access: SystemAccess, label: &'static str| {
            let inside = inside.clone();
            let overlap = overlap.clone();
            parallel_system(access, move |_view| {
                let peers = inside.fetch_add(1, Ordering::SeqCst);
                overlap.fetch_max(peers, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(20));
                inside.fetch_sub(1, Ordering::SeqCst);
            })
            .label(label)
        };

        // Two systems that write different components: they may overlap.
        let mut schedule = Schedule::new();
        schedule
            .add_system(
                Stage::Update,
                make(SystemAccess::new().writes::<Left>(), "a"),
            )
            .add_system(
                Stage::Update,
                make(SystemAccess::new().writes::<Right>(), "b"),
            );
        let mut world = World::new();
        world.insert_resource(Time::default());
        spawn_pairs(&mut world, 1);
        assert_eq!(schedule.run_order(Stage::Update, &mut world).len(), 1);
        schedule.run_stage(Stage::Update, &mut world);
        let independent_overlap = overlap.swap(0, Ordering::SeqCst);

        // Two systems that write the same component: they must not.
        let mut schedule = Schedule::new();
        schedule
            .add_system(
                Stage::Update,
                make(SystemAccess::new().writes::<Left>(), "a"),
            )
            .add_system(
                Stage::Update,
                make(SystemAccess::new().writes::<Left>(), "b"),
            );
        assert_eq!(schedule.run_order(Stage::Update, &mut world).len(), 2);
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(
            overlap.load(Ordering::SeqCst),
            0,
            "two systems writing the same component ran at the same time"
        );

        if tasks::thread_count() > 1 {
            assert_eq!(
                independent_overlap, 1,
                "two systems touching different components did not overlap"
            );
        }
    }

    #[test]
    fn parallel_and_serial_runs_agree_on_ticks_and_command_order() {
        // Commands record their own name as they are applied, so the world shows the order
        // they were merged in, not the order the systems happened to finish.
        let applied: Arc<Mutex<Vec<&'static str>>> = Arc::default();
        let changed: Arc<Mutex<Vec<usize>>> = Arc::default();

        let queueing =
            |access: SystemAccess, name: &'static str, applied: Arc<Mutex<Vec<&'static str>>>| {
                parallel_system(access.commands(), move |view| {
                    let applied = applied.clone();
                    view.commands()
                        .push(move |_| applied.lock().unwrap().push(name));
                })
            };

        let mut schedule = Schedule::new();
        let seen = changed.clone();
        schedule
            // Writes Left, and queues a command.
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Left>().commands(), {
                    let applied = applied.clone();
                    move |view| {
                        for left in view.query::<&mut Left>() {
                            left.0 += 1;
                        }
                        let applied = applied.clone();
                        view.commands()
                            .push(move |_| applied.lock().unwrap().push("left"));
                    }
                })
                .label("left"),
            )
            // Touches Right only, so it shares the layer, and queues its own.
            .add_system(
                Stage::Update,
                queueing(
                    SystemAccess::new().writes::<Right>(),
                    "right",
                    applied.clone(),
                )
                .label("right"),
            )
            // Runs after both and counts what changed since it last ran.
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().reads::<Left>(), move |view| {
                    seen.lock()
                        .unwrap()
                        .push(view.query_filtered::<Entity, Changed<Left>>().count());
                })
                .label("watch")
                .after("left"),
            );

        let mut world = World::new();
        world.insert_resource(Time::default());
        spawn_pairs(&mut world, 3);
        // "left" and "right" share a layer, so which finishes first is up to the pool.
        assert_eq!(
            schedule.run_order(Stage::Update, &mut world),
            vec![vec!["left", "right"], vec!["watch"]]
        );
        for _ in 0..2 {
            world
                .resource_mut::<Time>()
                .unwrap()
                .update_with_delta(Duration::from_millis(16));
            schedule.run(&mut world);
        }

        // "watch" sees the three Lefts "left" changed, on both frames, and never its own run.
        assert_eq!(*changed.lock().unwrap(), [3, 3]);
        // The commands were merged in serial order both times, whoever finished first.
        assert_eq!(*applied.lock().unwrap(), ["left", "right", "left", "right"]);
        let left: Vec<u32> = world.query_ref::<&Left>().map(|l| l.0).collect();
        assert_eq!(left, [2, 3, 4]);
    }

    #[test]
    fn a_parallel_system_can_read_and_write_resources() {
        struct Total(u32);
        let mut schedule = Schedule::new();
        schedule.add_system(
            Stage::Update,
            parallel_system(
                SystemAccess::new().reads::<Left>().resource_mut::<Total>(),
                |view| {
                    let sum: u32 = view.query::<&Left>().map(|l| l.0).sum();
                    view.resource_mut::<Total>().unwrap().0 = sum;
                },
            )
            .label("total"),
        );
        let mut world = World::new();
        world.insert_resource(Time::default());
        world.insert_resource(Total(0));
        spawn_pairs(&mut world, 5);
        schedule.run_stage(Stage::Update, &mut world);
        assert_eq!(world.resource::<Total>().unwrap().0, 1 + 2 + 3 + 4);
    }

    #[test]
    fn describe_names_every_stage_layer_and_declaration() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(
                Stage::Update,
                parallel_system(SystemAccess::new().writes::<Left>().commands(), |_| {})
                    .label("left"),
            )
            .add_system(Stage::Update, system(|_| {}).label("everything"));
        let text = schedule.describe(&mut World::new());
        assert!(text.contains("Update"));
        assert!(text.contains("layer 0"));
        assert!(text.contains("commands"));
        assert!(text.contains("everything [exclusive]"));
        assert!(text.contains("PreUpdate\n  (no systems)"));
    }
}
