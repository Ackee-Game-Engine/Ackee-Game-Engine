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
use crate::dynamic::{DynamicIter, DynamicQuery};
use crate::query::{Access, QueryData, QueryFilter, QueryIter};
use crate::world::{DynamicResourceId, World};
use std::ptr::NonNull;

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
    /// A declaration made by id rather than by Rust type (a module's system, Phase 26): the
    /// access is already resolved, and these are its names for diagnostics.
    resolved: Option<(Access, Vec<String>)>,
}

impl SystemAccess {
    pub fn new() -> Self {
        Self::default()
    }

    /// A declaration already resolved to ids against the world it will run in, with the names
    /// of what it touches for the schedule's description. Component ids are per world, so the
    /// access must come from the world the schedule runs.
    pub fn from_access(access: Access, names: Vec<String>) -> Self {
        Self {
            resolved: Some((access, names)),
            ..Self::default()
        }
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

    /// Whether the system said it reads or writes the resource `id`.
    pub fn declares_resource(&self, id: TypeId) -> bool {
        self.resource_reads
            .iter()
            .chain(&self.resource_writes)
            .any(|(declared, _)| *declared == id)
    }

    /// Whether this declaration says nothing, and so has to be treated as exclusive.
    pub fn is_exclusive(&self) -> bool {
        if let Some((access, _)) = &self.resolved {
            return access.is_exclusive();
        }
        self.exclusive
            || (self.reads.is_empty()
                && self.writes.is_empty()
                && self.resource_reads.is_empty()
                && self.resource_writes.is_empty())
    }

    /// The name of every component and resource named here, for diagnostics.
    pub fn names(&self) -> Vec<String> {
        if let Some((_, names)) = &self.resolved {
            return names.clone();
        }
        self.reads
            .iter()
            .chain(&self.writes)
            .map(|d| d.name.to_owned())
            .chain(
                self.resource_reads
                    .iter()
                    .chain(&self.resource_writes)
                    .map(|(_, name)| (*name).to_owned()),
            )
            .collect()
    }

    /// Turns the declaration into an [`Access`] against `world`, registering any component
    /// type the world has not seen — so a system that writes a component nothing has spawned
    /// yet still declares it properly.
    pub fn resolve(&self, world: &mut World) -> Access {
        if let Some((access, _)) = &self.resolved {
            return access.clone();
        }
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
            .and_then(|cell| cell.get().downcast_ref())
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

    /// Borrows a declared resource **and** the rest of the view at the same time.
    ///
    /// `resource_mut` borrows the whole view, so a system cannot hold a resource while it walks
    /// components — which is exactly what the systems that drive physics or a network session
    /// do. This hands out both: the declaration already says nothing else touches either, so
    /// the two are disjoint. The view `body` gets can no longer reach the resource itself, so
    /// it cannot alias the reference beside it.
    ///
    /// Unlike [`World::resource_scope`], the resource stays in the world: nothing is removed,
    /// so the world's shape does not change and other systems in the layer are undisturbed.
    ///
    /// Returns `None`, without calling `body`, if the world has no such resource.
    pub fn with_resource_mut<R: Send + Sync + 'static, U>(
        &mut self,
        body: impl FnOnce(&mut R, &mut SystemWorld<'_>) -> U,
    ) -> Option<U> {
        let type_id = TypeId::of::<R>();
        debug_assert!(
            self.access.allows_resource_write(type_id),
            "system `{}` writes resource `{}` without declaring it: add \
             `.resource_mut::<{1}>()` to its access",
            self.label,
            std::any::type_name::<R>(),
        );
        let cell = self.world.resource_cell(type_id)?;
        // SAFETY: this view is allowed to write the resource and nothing else may touch it
        // while the view exists; `without` takes it out of the inner view's reach, so the
        // reference below is the only one for as long as `body` runs.
        let resource = unsafe { cell.get_unchecked() }.downcast_mut::<R>()?;
        let mut without = self.access.clone();
        without.forget_resource(type_id);
        // SAFETY: the inner view is this view minus the resource, over the same world, so it
        // reaches strictly less than this one is entitled to.
        let mut inner = unsafe { SystemWorld::new(self.world, &without, self.label, self.ticks) };
        let result = body(resource, &mut inner);
        let mut queued = inner.take_commands();
        self.commands.append(&mut queued);
        Some(result)
    }

    /// Walks a [`DynamicQuery`] (Phase 26) through this view.
    ///
    /// Panics if the query reaches a component the system did not declare — in every build,
    /// not only debug ones: a module system's queries *are* its declaration, so a mismatch is a
    /// bug in the host, and the check is once per walk rather than per row.
    pub fn query_dynamic<'q>(&'q mut self, query: &'q mut DynamicQuery) -> DynamicIter<'q> {
        let wanted = query.access();
        for id in wanted.writes() {
            assert!(
                self.access.allows_write(id),
                "system `{}` writes component id {} through a dynamic query it did not declare",
                self.label,
                id.index()
            );
        }
        for id in wanted.reads() {
            assert!(
                self.access.allows_read(id),
                "system `{}` reads component id {} through a dynamic query it did not declare",
                self.label,
                id.index()
            );
        }
        // SAFETY: the query reaches only declared components (checked above), and this view's
        // contract is that nothing else touches them while it exists.
        unsafe { self.world.query_dynamic_shared(query, self.ticks) }
    }

    /// A dynamic resource's value for reading, if the world has it and the system declared it.
    pub fn dynamic_resource(&self, id: DynamicResourceId) -> Option<NonNull<u8>> {
        if !self.access.allows_dynamic_read(id) {
            return None;
        }
        self.world.dynamic_resource_ptr(id)
    }

    /// A dynamic resource's value for writing, if the world has it and the system declared a
    /// write. The pointer is the only one to the value while the view lives, by the layer's
    /// construction.
    pub fn dynamic_resource_mut(&mut self, id: DynamicResourceId) -> Option<NonNull<u8>> {
        if !self.access.allows_dynamic_write(id) {
            return None;
        }
        self.world.dynamic_resource_ptr(id)
    }

    /// The whole world, read only, for code that checks what it reaches itself (a module
    /// system's host, which walks only its declared queries and refuses the rest).
    ///
    /// # Safety
    /// The caller must not read any component or resource the view's access does not name
    /// while other systems of the layer may be writing it.
    pub unsafe fn world_unchecked(&self) -> &'w World {
        self.world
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
    /// Panics in a debug build if the system did not declare it.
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

    /// One entity's component, for writing, stamped as changed at this system's tick.
    ///
    /// Panics in a debug build if the system declared it only as a read, or not at all.
    /// Adding or removing a component is structural and still goes through
    /// [`commands`](Self::commands).
    pub fn get_mut<T: Component>(&mut self, entity: crate::Entity) -> Option<&mut T> {
        let id = self.world.component_id::<T>()?;
        debug_assert!(
            self.access.allows_write(id),
            "system `{}` writes component `{}` without declaring it: add \
             `.writes::<{1}>()` to its access",
            self.label,
            std::any::type_name::<T>(),
        );
        // SAFETY: the declaration says this view writes `T`, and the schedule runs no other
        // system that touches `T` at the same time, so this is the only reference to the value.
        let ptr = unsafe {
            self.world
                .get_mut_by_id_shared(entity, id, self.ticks.this_run)
        }?;
        // SAFETY: the pointer refers to a live `T` in the column for `T`.
        Some(unsafe { ptr.cast::<T>().as_mut() })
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

/// What a system's code can be written against: the whole [`World`], or a [`SystemWorld`] view
/// of it.
///
/// An engine system is one function taking `&mut impl WorldView`. The schedule then decides how
/// to run it — alone with the world, or in a layer with a view that checks its declaration —
/// without the system being written twice. The trait is deliberately small: it is what a system
/// can do *without changing the world's shape*. Spawning, despawning, and adding or removing a
/// component are structural and go through [`commands`](WorldView::commands), which the stage
/// applies once every system has finished.
pub trait WorldView {
    fn query<Q: QueryData>(&mut self) -> QueryIter<'_, Q>;
    fn query_filtered<Q: QueryData, F: QueryFilter>(&mut self) -> QueryIter<'_, Q, F>;
    fn resource<R: Send + Sync + 'static>(&self) -> Option<&R>;
    fn resource_mut<R: Send + Sync + 'static>(&mut self) -> Option<&mut R>;

    /// Borrows a resource and the rest of the view at once; see
    /// [`SystemWorld::with_resource_mut`].
    ///
    /// On a whole `World` the resource is taken out for the call and put back afterwards (as
    /// [`World::resource_scope`] does), so it is not reachable through the view either way.
    fn with_resource_mut<R: Send + Sync + 'static, U>(
        &mut self,
        body: impl FnOnce(&mut R, &mut SystemWorld<'_>) -> U,
    ) -> Option<U>;

    fn commands(&mut self) -> &mut CommandQueue;
    fn entity_count(&self) -> usize;
    fn is_alive(&self, entity: crate::Entity) -> bool;
    fn get<T: Component>(&self, entity: crate::Entity) -> Option<&T>;
    fn get_mut<T: Component>(&mut self, entity: crate::Entity) -> Option<&mut T>;
}

impl WorldView for SystemWorld<'_> {
    fn query<Q: QueryData>(&mut self) -> QueryIter<'_, Q> {
        SystemWorld::query(self)
    }
    fn query_filtered<Q: QueryData, F: QueryFilter>(&mut self) -> QueryIter<'_, Q, F> {
        SystemWorld::query_filtered(self)
    }
    fn resource<R: Send + Sync + 'static>(&self) -> Option<&R> {
        SystemWorld::resource(self)
    }
    fn resource_mut<R: Send + Sync + 'static>(&mut self) -> Option<&mut R> {
        SystemWorld::resource_mut(self)
    }
    fn with_resource_mut<R: Send + Sync + 'static, U>(
        &mut self,
        body: impl FnOnce(&mut R, &mut SystemWorld<'_>) -> U,
    ) -> Option<U> {
        SystemWorld::with_resource_mut(self, body)
    }
    fn commands(&mut self) -> &mut CommandQueue {
        SystemWorld::commands(self)
    }
    fn entity_count(&self) -> usize {
        SystemWorld::entity_count(self)
    }
    fn is_alive(&self, entity: crate::Entity) -> bool {
        SystemWorld::is_alive(self, entity)
    }
    fn get<T: Component>(&self, entity: crate::Entity) -> Option<&T> {
        SystemWorld::get(self, entity)
    }
    fn get_mut<T: Component>(&mut self, entity: crate::Entity) -> Option<&mut T> {
        SystemWorld::get_mut(self, entity)
    }
}

impl WorldView for World {
    fn query<Q: QueryData>(&mut self) -> QueryIter<'_, Q> {
        World::query(self)
    }
    fn query_filtered<Q: QueryData, F: QueryFilter>(&mut self) -> QueryIter<'_, Q, F> {
        World::query_filtered(self)
    }
    fn resource<R: Send + Sync + 'static>(&self) -> Option<&R> {
        World::resource(self)
    }
    fn resource_mut<R: Send + Sync + 'static>(&mut self) -> Option<&mut R> {
        World::resource_mut(self)
    }
    fn with_resource_mut<R: Send + Sync + 'static, U>(
        &mut self,
        body: impl FnOnce(&mut R, &mut SystemWorld<'_>) -> U,
    ) -> Option<U> {
        // The world can reach everything, so the view handed to `body` is an exclusive one and
        // would hand the resource out a second time. Take it out for the call, exactly as
        // `World::resource_scope` does, and put it back afterwards.
        let mut resource = self.remove_resource::<R>()?;
        let access = Access::exclusive();
        let ticks = Ticks {
            last_run: self.last_change_tick(),
            this_run: self.change_tick(),
        };
        // SAFETY: `&mut self` for the whole call, so nothing else can touch the world, and the
        // resource is not in it to be reached twice.
        let mut inner = unsafe { SystemWorld::new(self, &access, "world", ticks) };
        let result = body(&mut resource, &mut inner);
        let mut queued = inner.take_commands();
        drop(inner);
        self.commands().append(&mut queued);
        self.insert_resource(resource);
        Some(result)
    }
    fn commands(&mut self) -> &mut CommandQueue {
        World::commands(self)
    }
    fn entity_count(&self) -> usize {
        World::entity_count(self)
    }
    fn is_alive(&self, entity: crate::Entity) -> bool {
        World::is_alive(self, entity)
    }
    fn get<T: Component>(&self, entity: crate::Entity) -> Option<&T> {
        World::get(self, entity)
    }
    fn get_mut<T: Component>(&mut self, entity: crate::Entity) -> Option<&mut T> {
        World::get_mut(self, entity)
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
    fn get_mut_writes_one_entity_and_stamps_it_changed() {
        let mut world = world();
        let entity = world
            .query_ref::<(crate::Entity, &Health)>()
            .next()
            .unwrap()
            .0;
        world.clear_trackers();
        let access = SystemAccess::new().writes::<Health>().resolve(&mut world);
        {
            let mut view = world.system_view(&access, "healer");
            view.get_mut::<Health>(entity).unwrap().0 = 99;
        }
        assert_eq!(world.get::<Health>(entity).unwrap().0, 99);
        assert_eq!(
            world
                .query_ref_filtered::<crate::Entity, crate::Changed<Health>>()
                .count(),
            1,
            "the write was stamped with the system's tick"
        );
    }

    #[test]
    #[should_panic(expected = "without declaring it")]
    fn get_mut_on_an_undeclared_component_panics() {
        let mut world = world();
        let entity = world
            .query_ref::<(crate::Entity, &Health)>()
            .next()
            .unwrap()
            .0;
        let access = SystemAccess::new().reads::<Health>().resolve(&mut world);
        let mut view = world.system_view(&access, "healer");
        let _ = view.get_mut::<Health>(entity);
    }

    #[test]
    fn a_resource_can_be_read_twice_at_once() {
        // Reads of one resource held together, in one view and across two. They are shared
        // references: `get_unchecked`'s `&mut` promises no other reference exists, which two
        // reads held at once would break.
        let mut world = world();
        let reader = SystemAccess::new().resource::<Score>().resolve(&mut world);
        let other = SystemAccess::new().resource::<Score>().resolve(&mut world);
        assert!(!reader.conflicts_with(&other));
        let ticks = Ticks {
            last_run: 0,
            this_run: 1,
        };
        // SAFETY: two readers of one resource do not conflict, and neither view changes the
        // world's structure.
        let views =
            unsafe { world.system_views([(&reader, "first", ticks), (&other, "second", ticks)]) };
        let a = views[0].resource::<Score>().unwrap();
        let b = views[0].resource::<Score>().unwrap();
        let c = views[1].resource::<Score>().unwrap();
        assert_eq!(a.0 + b.0 + c.0, 0);
    }

    #[test]
    fn a_resource_and_the_components_can_be_held_at_once() {
        struct Tally {
            total: i32,
            seen: usize,
        }

        let mut world = world();
        let access = SystemAccess::new()
            .reads::<Health>()
            .writes::<Position>()
            .resource_mut::<Tally>()
            .resolve(&mut world);
        world.insert_resource(Tally { total: 0, seen: 0 });

        let mut view = world.system_view(&access, "tally");
        let ran = view.with_resource_mut(|tally: &mut Tally, view| {
            // The resource is held while the components are walked, which is the shape
            // `resource_mut` alone cannot express.
            for (health, position) in view.query::<(&Health, &mut Position)>() {
                tally.total += health.0;
                tally.seen += 1;
                position.0 += 1.0;
            }
            tally.total
        });
        assert_eq!(ran, Some(30));
        drop(view);

        assert_eq!(world.resource::<Tally>().unwrap().seen, 2);
        let positions: Vec<f32> = world.query_ref::<&Position>().map(|p| p.0).collect();
        assert_eq!(positions, [1.0, 6.0]);
    }

    #[test]
    fn with_resource_mut_on_a_world_puts_the_resource_back() {
        struct Tally(i32);
        let mut world = world();
        world.insert_resource(Tally(0));
        let total = WorldView::with_resource_mut(&mut world, |tally: &mut Tally, view| {
            for health in view.query::<&Health>() {
                tally.0 += health.0;
            }
            tally.0
        });
        assert_eq!(total, Some(30));
        assert_eq!(world.resource::<Tally>().unwrap().0, 30);
    }

    #[test]
    fn one_function_serves_a_world_and_a_view() {
        // This is how an engine system is written: once, against the trait.
        fn heal(world: &mut impl WorldView, amount: i32) {
            for health in world.query::<&mut Health>() {
                health.0 += amount;
            }
        }

        let mut world = world();
        heal(&mut world, 5);
        assert_eq!(
            world
                .query_ref::<&Health>()
                .map(|h| h.0)
                .collect::<Vec<_>>(),
            [15, 25]
        );

        let access = SystemAccess::new().writes::<Health>().resolve(&mut world);
        {
            let mut view = world.system_view(&access, "heal");
            heal(&mut view, 5);
        }
        assert_eq!(
            world
                .query_ref::<&Health>()
                .map(|h| h.0)
                .collect::<Vec<_>>(),
            [20, 30]
        );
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
