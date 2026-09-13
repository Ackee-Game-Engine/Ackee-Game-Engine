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
//! Within a stage, systems run in the order they were added unless a system names
//! others it must run [`before`](SystemSpec::before) or [`after`](SystemSpec::after).
//! The world's queued commands are applied at the end of every stage, and each system
//! sees `Added` / `Changed` filters relative to its own previous run.

use std::borrow::Cow;
use std::fmt;

use ackee_core::{FixedTime, Time};
use ackee_ecs::World;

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

type SystemFn = Box<dyn FnMut(&mut World)>;

/// A system and where it goes within its stage.
pub struct SystemSpec {
    run: SystemFn,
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
            .finish_non_exhaustive()
    }
}

/// Wraps a system function so it can be labelled and ordered.
pub fn system(run: impl FnMut(&mut World) + 'static) -> SystemSpec {
    SystemSpec {
        run: Box::new(run),
        label: None,
        before: Vec::new(),
        after: Vec::new(),
    }
}

impl SystemSpec {
    /// Names the system so others can order themselves around it (and in profiles).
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

struct Entry {
    spec: SystemSpec,
    /// Change tick at which the system last ran.
    last_run: u64,
}

#[derive(Default)]
struct StageSystems {
    entries: Vec<Entry>,
    /// Run order (indices into `entries`), rebuilt when systems are added.
    order: Vec<usize>,
    dirty: bool,
}

impl StageSystems {
    fn sort(&mut self, stage: Stage) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let n = self.entries.len();
        let index_of = |label: &str| {
            self.entries
                .iter()
                .position(|e| e.spec.label.as_deref() == Some(label))
        };
        // predecessors[b] lists the systems that must run before b.
        let mut predecessors = vec![Vec::new(); n];
        for (i, entry) in self.entries.iter().enumerate() {
            for label in &entry.spec.before {
                match index_of(label) {
                    Some(j) => predecessors[j].push(i),
                    None => ackee_core::log::warn!(
                        ?stage,
                        system = entry.spec.label.as_deref().unwrap_or("?"),
                        before = %label,
                        "ordering refers to a system that is not in this stage"
                    ),
                }
            }
            for label in &entry.spec.after {
                match index_of(label) {
                    Some(j) => predecessors[i].push(j),
                    None => ackee_core::log::warn!(
                        ?stage,
                        system = entry.spec.label.as_deref().unwrap_or("?"),
                        after = %label,
                        "ordering refers to a system that is not in this stage"
                    ),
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
                let names: Vec<_> = cycle
                    .iter()
                    .map(|&i| self.entries[i].spec.label.as_deref().unwrap_or("?"))
                    .collect();
                panic!("system ordering cycle in {stage:?} among {names:?}");
            }
        }
        self.order = order;
    }

    fn run(&mut self, stage: Stage, world: &mut World) {
        self.sort(stage);
        for &i in &self.order {
            let entry = &mut self.entries[i];
            let _scope = ackee_core::profile::is_enabled().then(|| {
                ackee_core::profile::scope(match &entry.spec.label {
                    Some(label) => format!("{label}"),
                    None => format!("{stage:?} system {i}"),
                })
            });
            world.set_last_change_tick(entry.last_run);
            (entry.spec.run)(world);
            entry.last_run = world.increment_change_tick();
        }
        world.apply_commands();
    }
}

/// The systems of an app, grouped by stage.
#[derive(Default)]
pub struct Schedule {
    stages: [StageSystems; 4],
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

    /// Adds a system to a stage.
    pub fn add_system(&mut self, stage: Stage, system: impl IntoSystemSpec) -> &mut Self {
        let systems = &mut self.stages[stage.index()];
        systems.entries.push(Entry {
            spec: system.into_system_spec(),
            last_run: 0,
        });
        systems.dirty = true;
        self
    }

    /// Number of systems in a stage.
    pub fn system_count(&self, stage: Stage) -> usize {
        self.stages[stage.index()].entries.len()
    }

    /// Labels of a stage's systems in run order (unlabelled systems show as `None`).
    pub fn run_order(&mut self, stage: Stage) -> Vec<Option<String>> {
        let systems = &mut self.stages[stage.index()];
        systems.sort(stage);
        systems
            .order
            .iter()
            .map(|&i| systems.entries[i].spec.label.as_deref().map(str::to_owned))
            .collect()
    }

    /// Runs one stage once.
    pub fn run_stage(&mut self, stage: Stage, world: &mut World) {
        self.stages[stage.index()].run(stage, world);
    }

    /// Runs a frame: pre-update, as many fixed updates as the frame's time allows,
    /// update and post-update. [`Time`] must already be advanced for this frame.
    ///
    /// Inserts a default [`FixedTime`] (60 Hz) if the world has none.
    pub fn run(&mut self, world: &mut World) {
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
        }

        self.run_stage(Stage::Update, world);
        self.run_stage(Stage::PostUpdate, world);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    fn log_system(log: &Rc<RefCell<Vec<String>>>, name: &'static str) -> SystemSpec {
        let log = log.clone();
        system(move |_| log.borrow_mut().push(name.to_owned())).label(name)
    }

    #[test]
    fn systems_keep_insertion_order_unless_constrained() {
        let log = Rc::new(RefCell::new(Vec::new()));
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
        assert_eq!(*log.borrow(), ["pre", "c", "a", "b", "d", "e", "post"]);
    }

    #[test]
    #[should_panic(expected = "cycle")]
    fn ordering_cycles_panic() {
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::Update, system(|_| {}).label("a").after("b"))
            .add_system(Stage::Update, system(|_| {}).label("b").after("a"));
        schedule.run_order(Stage::Update);
    }

    #[test]
    fn fixed_update_runs_once_per_accumulated_step() {
        let steps = Rc::new(RefCell::new(Vec::new()));
        let mut schedule = Schedule::new();
        let s = steps.clone();
        schedule.add_system(Stage::FixedUpdate, move |world: &mut World| {
            s.borrow_mut()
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
        assert_eq!(*steps.borrow(), [1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn each_system_sees_changes_since_its_own_last_run() {
        use ackee_ecs::{Changed, Component, Entity};
        struct Counter(u32);
        impl Component for Counter {}

        let seen = Rc::new(RefCell::new(Vec::new()));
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
                s.borrow_mut().push(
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
        assert_eq!(*seen.borrow(), [1, 0, 1, 0]);
    }

    #[test]
    fn commands_apply_at_the_end_of_each_stage() {
        use ackee_ecs::{Component, Entity};
        struct Marker;
        impl Component for Marker {}

        let counts = Rc::new(RefCell::new(Vec::new()));
        let mut schedule = Schedule::new();
        let c1 = counts.clone();
        let c2 = counts.clone();
        schedule
            .add_system(Stage::Update, |world: &mut World| {
                world.commands().spawn_bundle(Marker);
            })
            .add_system(Stage::Update, move |world: &mut World| {
                c1.borrow_mut()
                    .push(world.query_ref::<(Entity, &Marker)>().count());
            })
            .add_system(Stage::PostUpdate, move |world: &mut World| {
                c2.borrow_mut()
                    .push(world.query_ref::<(Entity, &Marker)>().count());
            });
        let mut world = World::new();
        world.insert_resource(Time::default());
        schedule.run(&mut world);
        assert_eq!(*counts.borrow(), [0, 1]);
    }
}
