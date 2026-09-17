//! What a system says it touches, and the view it gets when it runs in parallel.
//!
//! A system that takes `&mut World` can do anything, so the schedule has to assume it does and
//! run it alone. A system that declares its access instead gets a [`SystemWorld`], which can
//! reach exactly what the declaration named — and the schedule can then prove two such systems
//! cannot see each other and run them at the same time.
//!
//! ```
//! use ackee_ecs::{Component, SystemAccess, World};
//!
//! struct Position(f32);
//! impl Component for Position {}
//! struct Velocity(f32);
//! impl Component for Velocity {}
//! struct Gravity(f32);
//!
//! let access = SystemAccess::new()
//!     .writes::<Position>()
//!     .reads::<Velocity>()
//!     .resource::<Gravity>()
//!     .commands();
//!
//! let mut world = World::new();
//! world.spawn_bundle((Position(0.0), Velocity(2.0)));
//! world.insert_resource(Gravity(-9.81));
//!
//! let access = access.resolve(&mut world);
//! let mut view = world.system_view(&access, "movement");
//! let gravity = view.resource::<Gravity>().unwrap().0;
//! for (position, velocity) in view.query::<(&mut Position, &Velocity)>() {
//!     position.0 += velocity.0 + gravity;
//! }
//! ```
//!
//! Declarations are checked, not trusted — but only in debug builds, where every query and
//! resource fetch through a [`SystemWorld`] is compared against the declaration and an
//! undeclared one panics with the system's label. Release builds take the declaration at its
//! word, so the tests that exercise a system must run in debug.

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;

use crate::change::Ticks;
use crate::commands::CommandQueue;
use crate::component::{Component, ComponentId};
use crate::query::{Access, QueryData, QueryFilter, QueryIter};
use crate::world::World;

/// One component type named in a declaration, with what it takes to resolve it against a
/// world (component ids are per-world, and the type may not be registered yet).
#[derive(Clone, Copy)]
struct Declared {
    name: &'static str,
    register: fn(&mut World) -> ComponentId,
}

impl fmt::Debug for Declared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

/// What a system touches, declared when it is added and resolved when its stage first runs.
///
/// Anything not declared is not reachable: declaring `reads::<T>()` and then querying
/// `&mut T` panics in a debug build. Declaring nothing at all is [`exclusive`](Self::exclusive)
/// — the system takes `&mut World` and runs alone, which is what every system did before this
/// existed.
#[derive(Debug, Default, Clone)]
pub struct SystemAccess {
    reads: Vec<Declared>,
    writes: Vec<Declared>,
    resource_reads: Vec<(TypeId, &'static str)>,
    resource_writes: Vec<(TypeId, &'static str)>,
    commands: bool,
    exclusive: bool,
}

impl SystemAccess {
    pub fn new() -> Self {
        Self::default()
    }

    /// The system reads `T` (`&T` in a query).
    #[must_use]
    pub fn reads<T: Component>(mut self) -> Self {
        self.reads.push(Declared {
            name: std::any::type_name::<T>(),
            register: World::register_component::<T>,
        });
        self
    }

    /// The system writes `T` (`&mut T` in a query). Writing implies reading.
    #[must_use]
    pub fn writes<T: Component>(mut self) -> Self {
        self.writes.push(Declared {
            name: std::any::type_name::<T>(),
            register: World::register_component::<T>,
        });
        self
    }

    /// The system reads the resource `R`.
    #[must_use]
    pub fn resource<R: Send + Sync + 'static>(mut self) -> Self {
        self.resource_reads
            .push((TypeId::of::<R>(), std::any::type_name::<R>()));
        self
    }

    /// The system writes the resource `R`.
    #[must_use]
    pub fn resource_mut<R: Send + Sync + 'static>(mut self) -> Self {
        self.resource_writes
            .push((TypeId::of::<R>(), std::any::type_name::<R>()));
        self
    }

    /// The system queues commands. Each system has its own queue and the stage merges them in
    /// run order, so this never stops two systems running together.
    #[must_use]
    pub fn commands(mut self) -> Self {
        self.commands = true;
        self
    }

    /// The system takes the world whole and runs alone.
    #[must_use]
    pub fn exclusive(mut self) -> Self {
        self.exclusive = true;
        self
    }

    /// Whether this declaration says nothing, and so has to be treated as exclusive.
    pub fn is_exclusive(&self) -> bool {
        self.exclusive
            || (self.reads.is_empty()
                && self.writes.is_empty()
                && self.resource_reads.is_empty()
                && self.resource_writes.is_empty())
    }

    /// The name of every component and resource named here, for diagnostics.
    pub fn names(&self) -> Vec<&'static str> {
        self.reads
            .iter()
            .chain(&self.writes)
            .map(|d| d.name)
            .chain(
                self.resource_reads
                    .iter()
                    .chain(&self.resource_writes)
                    .map(|(_, name)| *name),
            )
            .collect()
    }

    /// Turns the declaration into an [`Access`] against `world`, registering any component
    /// type the world has not seen — so a system that writes a component nothing has spawned
    /// yet still declares it properly.
    pub fn resolve(&self, world: &mut World) -> Access {
        let mut access = Access::default();
        if self.is_exclusive() {
            access.set_exclusive();
            return access;
        }
        for declared in &self.reads {
            access.read((declared.register)(world));
        }
        for declared in &self.writes {
            access.write((declared.register)(world));
        }
        for (id, _) in &self.resource_reads {
            access.resource_read(*id);
        }
        for (id, _) in &self.resource_writes {
            access.resource_write(*id);
        }
        if self.commands {
            access.set_commands();
        }
        access
    }
}

/// A system's view of the world, limited to what the system declared.
///
/// The schedule hands one to every parallel system in a stage. Each may reach a different part
/// of the same world at the same time, which is sound because the schedule only runs systems
/// together when their declarations say they cannot overlap.
pub struct SystemWorld<'w> {
    world: &'w World,
    access: &'w Access,
    label: &'w str,
    commands: CommandQueue,
    ticks: Ticks,
    _not_sync: PhantomData<*const ()>,
}

// SAFETY: a `SystemWorld` reaches only the parts of the world its `Access` names, and the
// schedule builds views for systems whose accesses do not conflict, so no two views reach the
// same component or resource. `World` is `Sync`, so `&World` may cross to a worker thread;
// the raw pointer marker keeps the view itself from being shared while it is in use.
unsafe impl Send for SystemWorld<'_> {}

impl fmt::Debug for SystemWorld<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemWorld")
            .field("system", &self.label)
            .field("access", self.access)
            .finish_non_exhaustive()
    }
}

impl<'w> SystemWorld<'w> {
    /// # Safety
    /// While this view exists, nothing else may touch a component or resource that `access`
    /// names, and the world's structure must not change (no spawns, despawns, component
    /// additions or removals, and no resource inserted or removed).
    pub(crate) unsafe fn new(
        world: &'w World,
        access: &'w Access,
        label: &'w str,
        ticks: Ticks,
    ) -> Self {
        Self {
            world,
            access,
            label,
            commands: CommandQueue::default(),
            ticks,
            _not_sync: PhantomData,
        }
    }

    /// The label of the system this view belongs to.
    pub fn label(&self) -> &str {
        self.label
    }

    /// What this view is allowed to reach.
    pub fn access(&self) -> &Access {
        self.access
    }

    /// The tick window this system runs with: changes after `last_run` are new to it.
    pub fn ticks(&self) -> Ticks {
        self.ticks
    }

    /// This system's own command queue. The stage merges the queues in run order after every
    /// system has finished, so a command means the same thing at any thread count.
    pub fn commands(&mut self) -> &mut CommandQueue {
        &mut self.commands
    }

    /// Takes this system's commands, leaving the queue empty, for the stage to merge into the
    /// world's queue in run order.
    pub fn take_commands(&mut self) -> CommandQueue {
        std::mem::take(&mut self.commands)
    }

    /// Iterates over entities matching `Q`, e.g. `view.query::<(&mut A, &B)>()`.
    ///
    /// Panics in a debug build if `Q` touches anything the system did not declare.
    pub fn query<Q: QueryData>(&mut self) -> QueryIter<'_, Q> {
        self.query_filtered::<Q, ()>()
    }

    /// [`query`](Self::query), narrowed by the filter `F`.
    ///
    /// A filter only reads, but it still has to be declared: `Changed<Health>` reads `Health`.
    pub fn query_filtered<Q: QueryData, F: QueryFilter>(&mut self) -> QueryIter<'_, Q, F> {
        let (archetypes, components) = self.world.tables();
        #[cfg(debug_assertions)]
        {
            self.check_query::<Q, F>();
        }
        // SAFETY: the query only reaches components the declaration names (checked above in
        // debug builds), and this view's contract is that nothing else touches them while it
        // exists, so the iterator has the exclusive access it needs.
        unsafe { QueryIter::new(archetypes, components, self.ticks) }
    }

    /// The resource `R`, if the world has it.
    ///
    /// Panics in a debug build if the system did not declare it.
    pub fn resource<R: Send + Sync + 'static>(&self) -> Option<&R> {
        debug_assert!(
            self.access.allows_resource_read(TypeId::of::<R>()),
            "system `{}` reads resource `{}` without declaring it: add \
             `.resource::<{1}>()` to its access",
            self.label,
            std::any::type_name::<R>(),
        );
        self.world
            .resource_cell(TypeId::of::<R>())
            .and_then(|cell| {
                // SAFETY: a shared reborrow of a resource this view is allowed to read, and no
                // other view may write it while this one exists.
                unsafe { cell.get_unchecked() }.downcast_ref()
            })
    }

    /// The resource `R` for writing, if the world has it.
    ///
    /// Panics in a debug build if the system declared it only as a read, or not at all.
    pub fn resource_mut<R: Send + Sync + 'static>(&mut self) -> Option<&mut R> {
        debug_assert!(
            self.access.allows_resource_write(TypeId::of::<R>()),
            "system `{}` writes resource `{}` without declaring it: add \
             `.resource_mut::<{1}>()` to its access",
            self.label,
            std::any::type_name::<R>(),
        );
        self.world
            .resource_cell(TypeId::of::<R>())
            .and_then(|cell| {
                // SAFETY: this view is allowed to write the resource, and its contract is that
                // nothing else touches it meanwhile, so the reference is unique.
                unsafe { cell.get_unchecked() }.downcast_mut()
            })
    }

    /// Number of live entities. Structural reads like this are always allowed: the world's
    /// shape cannot change while a stage runs.
    pub fn entity_count(&self) -> usize {
        self.world.entity_count()
    }

    /// Whether the entity is alive.
    pub fn is_alive(&self, entity: crate::Entity) -> bool {
        self.world.is_alive(entity)
    }

    /// One entity's component.
    ///
    /// Panics in a debug build if the system did not declare it. There is no `get_mut`: a
    /// parallel system writes through a query, or defers the change to its command queue.
    pub fn get<T: Component>(&self, entity: crate::Entity) -> Option<&T> {
        #[cfg(debug_assertions)]
        {
            let id = self.world.component_id::<T>();
            debug_assert!(
                id.is_none_or(|id| self.access.allows_read(id)),
                "system `{}` reads component `{}` without declaring it: add \
                 `.reads::<{1}>()` to its access",
                self.label,
                std::any::type_name::<T>(),
            );
        }
        self.world.get::<T>(entity)
    }

    /// Compares a query's own access with the declaration, and panics naming both the system
    /// and what it reached for. Debug builds only.
    #[cfg(debug_assertions)]
    fn check_query<Q: QueryData, F: QueryFilter>(&self) {
        let (_, components) = self.world.tables();
        let mut wanted = Access::default();
        if let Some(state) = Q::init_state(components) {
            Q::update_access(state, &mut wanted);
        }
        if let Some(state) = F::init_state(components) {
            F::update_access(state, &mut wanted);
        }
        for id in wanted.writes() {
            assert!(
                self.access.allows_write(id),
                "system `{}` writes component id {} through query `{}` without declaring it; \
                 it declared {:?}",
                self.label,
                id.index(),
                std::any::type_name::<Q>(),
                self.access,
            );
        }
        for id in wanted.reads() {
            assert!(
                self.access.allows_read(id),
                "system `{}` reads component id {} through query `{}` (or its filter `{}`) \
                 without declaring it; it declared {:?}",
                self.label,
                id.index(),
                std::any::type_name::<Q>(),
                std::any::type_name::<F>(),
                self.access,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::World;

    struct Position(f32);
    impl Component for Position {}
    struct Velocity(f32);
    impl Component for Velocity {}
    struct Health(i32);
    impl Component for Health {}
    struct Score(u32);

    fn world() -> World {
        let mut world = World::new();
        world.spawn_bundle((Position(0.0), Velocity(1.0), Health(10)));
        world.spawn_bundle((Position(5.0), Velocity(2.0), Health(20)));
        world.insert_resource(Score(0));
        world
    }

    #[test]
    fn a_declared_system_reaches_what_it_declared() {
        let mut world = world();
        let access = SystemAccess::new()
            .writes::<Position>()
            .reads::<Velocity>()
            .resource_mut::<Score>()
            .resolve(&mut world);
        let mut view = world.system_view(&access, "movement");
        for (position, velocity) in view.query::<(&mut Position, &Velocity)>() {
            position.0 += velocity.0;
        }
        view.resource_mut::<Score>().unwrap().0 += 1;
        drop(view);
        let positions: Vec<f32> = world.query_ref::<&Position>().map(|p| p.0).collect();
        assert_eq!(positions, [1.0, 7.0]);
        assert_eq!(world.resource::<Score>().unwrap().0, 1);
    }

    #[test]
    #[should_panic(expected = "without declaring it")]
    fn an_undeclared_write_panics_with_the_system_label() {
        let mut world = world();
        let access = SystemAccess::new().reads::<Velocity>().resolve(&mut world);
        let mut view = world.system_view(&access, "movement");
        for health in view.query::<&mut Health>() {
            health.0 += 1;
        }
    }

    #[test]
    #[should_panic(expected = "without declaring it")]
    fn an_undeclared_resource_panics() {
        let mut world = world();
        let access = SystemAccess::new().reads::<Velocity>().resolve(&mut world);
        let view = world.system_view(&access, "scoring");
        let _ = view.resource::<Score>();
    }

    #[test]
    fn declaring_a_write_allows_reading_it() {
        let mut world = world();
        let access = SystemAccess::new().writes::<Position>().resolve(&mut world);
        let mut view = world.system_view(&access, "reader");
        assert_eq!(view.query::<&Position>().count(), 2);
    }

    #[test]
    fn declaring_nothing_is_exclusive_and_conflicts_with_everything() {
        let mut world = world();
        let nothing = SystemAccess::new().resolve(&mut world);
        let reader = SystemAccess::new().reads::<Position>().resolve(&mut world);
        assert!(nothing.is_exclusive());
        assert!(nothing.conflicts_with(&reader));
        assert!(reader.conflicts_with(&nothing));
    }

    #[test]
    fn readers_agree_and_a_writer_does_not() {
        let mut world = world();
        let read_position = SystemAccess::new().reads::<Position>().resolve(&mut world);
        let read_again = SystemAccess::new()
            .reads::<Position>()
            .reads::<Velocity>()
            .resolve(&mut world);
        let write_position = SystemAccess::new().writes::<Position>().resolve(&mut world);
        let write_health = SystemAccess::new().writes::<Health>().resolve(&mut world);

        assert!(!read_position.conflicts_with(&read_again));
        assert!(read_position.conflicts_with(&write_position));
        assert!(write_position.conflicts_with(&read_position));
        assert!(!read_position.conflicts_with(&write_health));
        assert!(!write_health.conflicts_with(&write_position));
    }

    #[test]
    fn resources_conflict_the_same_way() {
        let mut world = world();
        let read = SystemAccess::new().resource::<Score>().resolve(&mut world);
        let read_too = SystemAccess::new().resource::<Score>().resolve(&mut world);
        let write = SystemAccess::new()
            .resource_mut::<Score>()
            .resolve(&mut world);
        assert!(!read.conflicts_with(&read_too));
        assert!(read.conflicts_with(&write));
    }

    #[test]
    fn commands_never_conflict() {
        let mut world = world();
        let one = SystemAccess::new()
            .reads::<Position>()
            .commands()
            .resolve(&mut world);
        let two = SystemAccess::new()
            .reads::<Velocity>()
            .commands()
            .resolve(&mut world);
        assert!(!one.conflicts_with(&two));
        assert!(one.uses_commands());
    }

    #[test]
    fn a_views_commands_are_its_own_until_the_stage_takes_them() {
        let mut world = world();
        let access = SystemAccess::new()
            .reads::<Health>()
            .commands()
            .resolve(&mut world);
        let mut queued = {
            let mut view = world.system_view(&access, "reaper");
            let dead: Vec<_> = view
                .query::<(crate::Entity, &Health)>()
                .filter(|(_, health)| health.0 < 15)
                .map(|(entity, _)| entity)
                .collect();
            for entity in dead {
                view.commands().despawn(entity);
            }
            view.take_commands()
        };
        // Nothing has happened to the world yet: the queue is the system's own.
        assert_eq!(world.entity_count(), 2);
        queued.apply(&mut world);
        assert_eq!(world.entity_count(), 1);
    }

    #[test]
    fn a_view_is_send_and_the_world_is_sync() {
        fn assert_send<T: Send>() {}
        fn assert_sync<T: Sync>() {}
        assert_send::<SystemWorld<'_>>();
        assert_sync::<World>();
        assert_send::<&World>();
    }

    #[test]
    fn two_views_of_one_world_read_and_write_side_by_side() {
        let mut world = world();
        let writer = SystemAccess::new().writes::<Position>().resolve(&mut world);
        let reader = SystemAccess::new().reads::<Health>().resolve(&mut world);
        assert!(!writer.conflicts_with(&reader));

        // SAFETY: the two accesses do not conflict, and neither view changes the world's
        // structure.
        let mut views = unsafe {
            world.system_views([
                (
                    &writer,
                    "movement",
                    Ticks {
                        last_run: 0,
                        this_run: 1,
                    },
                ),
                (
                    &reader,
                    "vitals",
                    Ticks {
                        last_run: 0,
                        this_run: 1,
                    },
                ),
            ])
        };
        let (movement, vitals) = views.split_at_mut(1);
        let total: i32 = vitals[0].query::<&Health>().map(|h| h.0).sum();
        for position in movement[0].query::<&mut Position>() {
            position.0 += 1.0;
        }
        assert_eq!(total, 30);
        drop(views);
        let positions: Vec<f32> = world.query_ref::<&Position>().map(|p| p.0).collect();
        assert_eq!(positions, [1.0, 6.0]);
    }
}
