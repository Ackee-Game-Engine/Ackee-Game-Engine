//! The [`World`]: entities, component storage and resources.

use std::any::{Any, TypeId};
use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::fmt;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::ptr::NonNull;
use std::thread::ThreadId;

use crate::archetype::{Archetype, ArchetypeId};
use crate::blob_vec::BlobVec;
use crate::bundle::Bundle;
use crate::change::{ComponentTicks, Ticks};
use crate::commands::CommandQueue;
use crate::component::{Component, ComponentDescriptor, ComponentId, Components};
use crate::entity::{Entities, Entity, EntityLocation};
use crate::error::EcsError;
use crate::query::{Access, QueryData, QueryFilter, QueryIter, ReadOnlyQueryData};
use crate::system::SystemWorld;

mod by_id;
use by_id::DynamicResource;
pub use by_id::{DynamicResourceId, MigrateFn};

/// A resource, reachable mutably through a shared borrow of the world.
///
/// The schedule runs systems in parallel only when their declared access says they cannot
/// see the same resource, and [`SystemWorld`](crate::SystemWorld) is the only thing that
/// reaches through the cell. Everything else goes through `&mut World` as before.
#[repr(transparent)]
pub(crate) struct ResourceCell(UnsafeCell<Box<dyn Any + Send + Sync>>);

// SAFETY: the boxed value is `Send + Sync`. The cell hands out a mutable reference only
// through `get_unchecked`, whose caller must already hold exclusive access to this resource.
unsafe impl Sync for ResourceCell {}

impl ResourceCell {
    fn new(value: Box<dyn Any + Send + Sync>) -> Self {
        Self(UnsafeCell::new(value))
    }

    /// The value, shared. Every read through `&World` comes here, a
    /// [`SystemWorld`](crate::SystemWorld)'s included: any number of shared references may
    /// coexist, where two from [`get_unchecked`](Self::get_unchecked) would be two `&mut` to
    /// one value.
    pub(crate) fn get(&self) -> &(dyn Any + Send + Sync) {
        // SAFETY: a shared borrow of the cell is a shared borrow of the value. Nothing mutable
        // is reached through `get`, and the cell is never aliased mutably while a `&World`
        // exists outside a `SystemWorld`; inside one, the schedule never runs a view that
        // writes a resource beside a view that reads it.
        unsafe { &**self.0.get() }
    }

    fn get_mut(&mut self) -> &mut (dyn Any + Send + Sync) {
        &mut **self.0.get_mut()
    }

    /// # Safety
    /// The caller must hold exclusive access to this resource for the returned lifetime: no
    /// other reference to it may exist, on this thread or another.
    pub(crate) unsafe fn get_unchecked<'a>(&self) -> &'a mut (dyn Any + Send + Sync) {
        // SAFETY: the caller's contract.
        unsafe { &mut **self.0.get() }
    }

    fn into_inner(self) -> Box<dyn Any + Send + Sync> {
        self.0.into_inner()
    }
}

/// A value only its own thread may touch.
///
/// The world may hold resources that are not `Send` (GPU or audio handles on the web). Keeping
/// them here lets the world itself be `Sync` — which parallel systems need — while an access
/// from any other thread panics with the type's name instead of racing.
struct MainThreadOnly<T> {
    owner: ThreadId,
    value: T,
}

// SAFETY: `get` and `get_mut` panic unless they are called on `owner`, so the value inside is
// only ever reached from the thread that created it. The wrapper is deliberately not `Send`,
// so it is also dropped there.
unsafe impl<T> Sync for MainThreadOnly<T> {}

impl<T> MainThreadOnly<T> {
    fn new(value: T) -> Self {
        Self {
            owner: std::thread::current().id(),
            value,
        }
    }

    fn check(&self) {
        assert!(
            std::thread::current().id() == self.owner,
            "non-Send resources belong to the thread that created the world; \
             they cannot be reached from {:?}",
            std::thread::current().id()
        );
    }

    fn get(&self) -> &T {
        self.check();
        &self.value
    }

    fn get_mut(&mut self) -> &mut T {
        self.check();
        &mut self.value
    }
}

/// Owns all entities, their components, and global resources.
///
/// A world may hold [non-`Send` resources](World::insert_non_send), so it is not `Send`: it
/// stays on the thread that created it. It is `Sync`, so parallel systems can share it.
pub struct World {
    entities: Entities,
    components: Components,
    archetypes: Vec<Archetype>,
    archetype_ids: HashMap<Box<[ComponentId]>, ArchetypeId>,
    /// The archetypes that have each component, by component index, in creation order.
    archetypes_with: Vec<Vec<ArchetypeId>>,
    resources: HashMap<TypeId, ResourceCell>,
    /// Resources described at run time and keyed by id (Phase 26's module resources).
    dynamic_resources: Vec<Option<DynamicResource>>,
    dynamic_resource_ids: HashMap<String, DynamicResourceId>,
    non_send: MainThreadOnly<HashMap<TypeId, Box<dyn Any>>>,
    /// The tick that additions and mutable access are stamped with.
    change_tick: u64,
    /// Changes stamped after this tick count as new for `Added` / `Changed` filters.
    last_change_tick: u64,
    commands: CommandQueue,
    /// The exclusive system running now and what it declared of the guarded resources
    /// ([`ResourceGuard`]); checked in debug builds only.
    guard: Option<ResourceGuard>,
    /// Required components and observers (Phase 66).
    pub(crate) reactivity: crate::reactive::Reactivity,
}

/// Resources an exclusive system may only touch if it said so (Phase 23).
///
/// A system that takes the whole world can reach any resource, so nothing stops one from
/// touching a resource that another thread may be using -- the renderer, once it draws on a
/// thread of its own. A schedule names such resources, and around each exclusive system it
/// hands the world a guard: the system's label, the guarded resources, and which of them the
/// system declared. In a debug build, fetching, borrowing or removing a guarded resource the
/// system did not declare panics with the system's name, whether or not the resource is there,
/// so an undeclared access is found by the first test that runs it rather than by a frame that
/// quietly finds the resource missing. Asking whether it exists
/// ([`World::contains_resource`]) touches nothing and is always allowed. Release builds do not
/// check.
#[derive(Debug, Clone, Default)]
pub struct ResourceGuard {
    /// The system's label, for the panic.
    pub system: String,
    /// The guarded resources, with their names.
    pub guarded: Vec<(TypeId, &'static str)>,
    /// The guarded resources the system declared.
    pub declared: Vec<TypeId>,
}

impl ResourceGuard {
    /// Panics if `id` is guarded and was not declared.
    #[cfg(debug_assertions)]
    fn check(&self, id: TypeId) {
        if let Some((_, name)) = self.guarded.iter().find(|(guarded, _)| *guarded == id)
            && !self.declared.contains(&id)
        {
            panic!(
                "system `{}` touches resource `{name}` without declaring it: add \
                 `.resource_mut::<{name}>()` (or `.resource`) to the system",
                self.system,
            );
        }
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for World {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("World")
            .field("entities", &self.entities.len())
            .field("archetypes", &self.archetypes.len())
            .field("component_types", &self.components.len())
            .field("resources", &self.resources.len())
            .field("non_send_resources", &self.non_send.value.len())
            .field("change_tick", &self.change_tick)
            .finish()
    }
}

impl World {
    pub fn new() -> Self {
        let mut world = Self {
            entities: Entities::default(),
            components: Components::default(),
            archetypes: Vec::new(),
            archetype_ids: HashMap::new(),
            archetypes_with: Vec::new(),
            resources: HashMap::new(),
            dynamic_resources: Vec::new(),
            dynamic_resource_ids: HashMap::new(),
            non_send: MainThreadOnly::new(HashMap::new()),
            change_tick: 1,
            last_change_tick: 0,
            commands: CommandQueue::default(),
            guard: None,
            reactivity: Default::default(),
        };
        let empty = world.archetype_for(&[]);
        debug_assert_eq!(empty, ArchetypeId::EMPTY);
        world
    }

    // ----- Change ticks -------------------------------------------------------------

    /// The tick that additions and mutable access are currently stamped with.
    pub fn change_tick(&self) -> u64 {
        self.change_tick
    }

    /// Changes stamped after this tick are reported by `Added` and `Changed` filters.
    pub fn last_change_tick(&self) -> u64 {
        self.last_change_tick
    }

    /// Sets the tick after which changes count as new, typically the tick at which the
    /// system about to run last ran.
    pub fn set_last_change_tick(&mut self, tick: u64) {
        self.last_change_tick = tick;
    }

    /// Advances the change tick and returns the tick that was current until now.
    ///
    /// A schedule calls this after each system and remembers the returned tick as the
    /// system's last run, so the system's own changes are not reported back to it.
    pub fn increment_change_tick(&mut self) -> u64 {
        let tick = self.change_tick;
        self.change_tick += 1;
        tick
    }

    /// Sets the tick that mutable access is stamped with.
    ///
    /// A schedule assigns every system in a stage its tick before the stage starts, in run
    /// order, so `Added` and `Changed` never depend on which thread finished first.
    pub fn set_change_tick(&mut self, tick: u64) {
        self.change_tick = tick;
    }

    /// Marks every change so far as seen: later `Added` / `Changed` filters only report
    /// what happens after this call. For code that runs without a schedule.
    pub fn clear_trackers(&mut self) {
        self.last_change_tick = self.increment_change_tick();
    }

    fn ticks(&self) -> Ticks {
        Ticks {
            last_run: self.last_change_tick,
            this_run: self.change_tick,
        }
    }

    /// The ticks of an entity's component, if it has it.
    pub fn component_ticks<T: Component>(&self, entity: Entity) -> Option<ComponentTicks> {
        self.ticks_by_id(entity, self.components.id_of::<T>()?)
    }

    /// [`World::component_ticks`] by component id.
    pub fn ticks_by_id(&self, entity: Entity, id: ComponentId) -> Option<ComponentTicks> {
        let location = self.entities.location(entity)?;
        let column = self.archetypes[location.archetype.index()].column(id)?;
        Some(column.ticks(location.row))
    }

    /// The components an entity has, in id order.
    pub fn components_of(&self, entity: Entity) -> Vec<ComponentId> {
        self.entities
            .location(entity)
            .map(|location| {
                self.archetypes[location.archetype.index()]
                    .components
                    .to_vec()
            })
            .unwrap_or_default()
    }

    // ----- Deferred commands --------------------------------------------------------

    /// The world's own command queue, applied by [`World::apply_commands`] (which a
    /// schedule calls at the end of every stage).
    pub fn commands(&mut self) -> &mut CommandQueue {
        &mut self.commands
    }

    /// Applies the world's queued commands, including any they queue in turn, then runs the
    /// observers of what they did ([`World::flush_observers`]).
    pub fn apply_commands(&mut self) {
        while !self.commands.is_empty() {
            let mut queue = std::mem::take(&mut self.commands);
            queue.apply(self);
        }
        self.flush_observers();
    }

    // ----- Component registration -------------------------------------------------

    /// Registers a Rust component type (idempotent) and returns its id.
    pub fn register_component<T: Component>(&mut self) -> ComponentId {
        // Every insert comes here: look the type up before building a descriptor, which
        // allocates its name.
        if let Some(id) = self.components.id_of::<T>() {
            return id;
        }
        self.components
            .register(ComponentDescriptor::of::<T>())
            .unwrap_or_else(|e| panic!("failed to register {}: {e}", std::any::type_name::<T>()))
    }

    /// Registers a component from a runtime descriptor (e.g. a C++ component).
    pub fn register_component_descriptor(
        &mut self,
        descriptor: ComponentDescriptor,
    ) -> Result<ComponentId, EcsError> {
        self.components.register(descriptor)
    }

    pub fn component_id<T: Component>(&self) -> Option<ComponentId> {
        self.components.id_of::<T>()
    }

    pub fn component_id_by_name(&self, name: &str) -> Option<ComponentId> {
        self.components.id_by_name(name)
    }

    pub fn component_descriptor(&self, id: ComponentId) -> Option<&ComponentDescriptor> {
        self.components.get(id)
    }

    // ----- Entities -----------------------------------------------------------------

    /// Number of live entities.
    pub fn entity_count(&self) -> usize {
        self.entities.len()
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        self.entities.location(entity).is_some()
    }

    /// How many entities this world has ever despawned. It only grows, so code that keeps
    /// something per entity can tell that none has gone since it last looked without asking
    /// after each one.
    pub fn despawn_count(&self) -> u64 {
        self.entities.freed()
    }

    /// Where the entity comes in the order queries visit entities, or `None` if it isn't
    /// alive: sorting by it puts entities gathered some other way in the order a query would
    /// have given them. Adding or removing components, and despawning, change it.
    pub fn query_position(&self, entity: Entity) -> Option<(usize, usize)> {
        let location = self.entities.location(entity)?;
        Some((location.archetype.index(), location.row))
    }

    /// Spawns an entity with no components.
    pub fn spawn(&mut self) -> Entity {
        self.spawn_bundle(())
    }

    /// Spawns an entity with a component or tuple of components.
    ///
    /// Panics if the bundle contains the same component type twice.
    pub fn spawn_bundle<B: Bundle>(&mut self, bundle: B) -> Entity {
        let mut ids = Vec::new();
        B::register_components(self, &mut ids);
        let added = self.reactive().then(|| ids.clone());
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert!(
            sorted.windows(2).all(|w| w[0] != w[1]),
            "bundle {} contains duplicate component types",
            std::any::type_name::<B>()
        );

        let archetype_id = self.archetype_for(&sorted);
        let entity = self.entities.alloc();
        let tick = self.change_tick;
        let archetype = &mut self.archetypes[archetype_id.index()];
        let row = archetype.len();
        let mut ids = ids.into_iter();
        bundle.take_components(&mut |ptr| {
            let id = ids
                .next()
                .expect("bundle yields one value per registered id");
            let column = archetype
                .column_index(id)
                .expect("archetype has every bundle component");
            // SAFETY: the Bundle contract guarantees `ptr` is a valid value of component `id`
            // whose ownership is handed to us.
            unsafe { archetype.columns[column].push(ptr, tick) };
        });
        archetype.entities.push(entity);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype: archetype_id,
                row,
            },
        );
        // Requirements and observers, in the bundle's own order.
        for id in added.into_iter().flatten() {
            self.on_added(entity, id);
        }
        entity
    }

    /// Despawns an entity and drops its components. Returns `false` if it was not alive.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        if self.reactive() {
            self.on_despawning(entity);
        }
        let Some(location) = self.entities.location(entity) else {
            return false;
        };
        let archetype = &mut self.archetypes[location.archetype.index()];
        for column in archetype.columns.iter_mut() {
            // SAFETY: the entity's row is in bounds for every column of its archetype.
            unsafe { column.swap_remove_and_drop(location.row) };
        }
        archetype.entities.swap_remove(location.row);
        if let Some(&moved) = archetype.entities.get(location.row) {
            self.entities.set_location(moved, location);
        }
        self.entities.free(entity);
        true
    }

    // ----- Component access ----------------------------------------------------------

    /// Adds a component, replacing (and dropping) any existing value of that type.
    pub fn insert<T: Component>(&mut self, entity: Entity, value: T) -> Result<(), EcsError> {
        let id = self.register_component::<T>();
        let mut value = ManuallyDrop::new(value);
        let ptr = NonNull::from(&mut *value).cast::<u8>();
        // SAFETY: `id` is the component id of `T` and `ptr` points to a valid `T` that we
        // own. On success its ownership moves into the world.
        let result = unsafe { self.insert_by_id(entity, id, ptr) };
        if result.is_err() {
            // SAFETY: on error the world did not take ownership, so we drop it once here.
            unsafe { ManuallyDrop::drop(&mut value) };
        }
        result
    }

    /// Adds a component by id, moving the value's bytes from `value`.
    ///
    /// # Safety
    /// `value` must point to a valid value of the component type registered as `id`.
    /// On `Ok`, ownership moves into the world and the caller must not drop or use the
    /// value. On `Err`, the caller keeps ownership.
    pub unsafe fn insert_by_id(
        &mut self,
        entity: Entity,
        id: ComponentId,
        value: NonNull<u8>,
    ) -> Result<(), EcsError> {
        if self.components.get(id).is_none() {
            return Err(EcsError::UnknownComponent(id));
        }
        let location = self
            .entities
            .location(entity)
            .ok_or(EcsError::NoSuchEntity(entity))?;
        let tick = self.change_tick;
        let archetype = &mut self.archetypes[location.archetype.index()];
        if let Some(column) = archetype.column_index(id) {
            // SAFETY: the row is in bounds and `value` is valid for this column (caller contract).
            unsafe { archetype.columns[column].replace(location.row, value.as_ptr(), tick) };
            return Ok(());
        }
        let target = self.add_edge(location.archetype, id);
        // SAFETY: `target` = source components + `id`, and `value` is a valid `id` value.
        unsafe { self.move_entity(entity, location, target, Some((id, value.as_ptr())), None) };
        if self.reactive() {
            self.on_added(entity, id);
        }
        Ok(())
    }

    /// Removes a component and returns it, or `None` if the entity doesn't have it.
    pub fn remove<T: Component>(&mut self, entity: Entity) -> Option<T> {
        let id = self.components.id_of::<T>()?;
        if !self.has_by_id(entity, id) {
            return None;
        }
        if self.reactive() {
            self.on_removing(entity, id);
        }
        // An observer may have removed it, or despawned the entity, itself.
        let location = self.entities.location(entity)?;
        if !self.archetypes[location.archetype.index()].has(id) {
            return None;
        }
        let target = self.remove_edge(location.archetype, id);
        let mut out = MaybeUninit::<T>::uninit();
        // SAFETY: `target` = source components - `id`; the removed `T` is moved into `out`.
        unsafe {
            self.move_entity(
                entity,
                location,
                target,
                None,
                Some(out.as_mut_ptr().cast()),
            );
            Some(out.assume_init())
        }
    }

    /// Removes and drops a component by id. Returns `false` if it wasn't present.
    pub fn remove_by_id(&mut self, entity: Entity, id: ComponentId) -> bool {
        if self.reactive() && self.has_by_id(entity, id) {
            self.on_removing(entity, id);
        }
        let Some(location) = self.entities.location(entity) else {
            return false;
        };
        if !self.archetypes[location.archetype.index()].has(id) {
            return false;
        }
        let target = self.remove_edge(location.archetype, id);
        // SAFETY: `target` = source components - `id`; the removed value is dropped.
        unsafe { self.move_entity(entity, location, target, None, None) };
        true
    }

    pub fn has<T: Component>(&self, entity: Entity) -> bool {
        self.components
            .id_of::<T>()
            .is_some_and(|id| self.has_by_id(entity, id))
    }

    pub fn has_by_id(&self, entity: Entity, id: ComponentId) -> bool {
        self.entities
            .location(entity)
            .is_some_and(|loc| self.archetypes[loc.archetype.index()].has(id))
    }

    pub fn get<T: Component>(&self, entity: Entity) -> Option<&T> {
        let id = self.components.id_of::<T>()?;
        // SAFETY: the pointer refers to a live `T`, borrowed immutably along with `self`.
        self.get_by_id(entity, id)
            .map(|ptr| unsafe { ptr.cast::<T>().as_ref() })
    }

    pub fn get_mut<T: Component>(&mut self, entity: Entity) -> Option<&mut T> {
        let id = self.components.id_of::<T>()?;
        // SAFETY: the pointer refers to a live `T`, borrowed mutably along with `self`.
        self.get_mut_by_id(entity, id)
            .map(|ptr| unsafe { ptr.cast::<T>().as_mut() })
    }

    /// Pointer to a component value. Valid until the world is next mutated.
    pub fn get_by_id(&self, entity: Entity, id: ComponentId) -> Option<NonNull<u8>> {
        let location = self.entities.location(entity)?;
        let column = self.archetypes[location.archetype.index()].column(id)?;
        Some(column.get_ptr(location.row))
    }

    /// Pointer to a component value, for writing. Valid until the world is next mutated.
    ///
    /// Marks the value as changed.
    pub fn get_mut_by_id(&mut self, entity: Entity, id: ComponentId) -> Option<NonNull<u8>> {
        let location = self.entities.location(entity)?;
        let tick = self.change_tick;
        let archetype = &mut self.archetypes[location.archetype.index()];
        let column = &mut archetype.columns[archetype.column_index(id)?];
        column.mark_changed(location.row, tick);
        Some(column.get_ptr(location.row))
    }

    /// All live entities that have the component `id` (for runtime-typed code such as
    /// script dispatch, which cannot name the component type statically).
    pub fn entities_with(&self, id: ComponentId) -> Vec<Entity> {
        // The index holds exactly the archetypes that have `id`, in creation order, which is
        // the order a walk of every archetype would have found them in.
        self.archetypes_with
            .get(id.index() as usize)
            .into_iter()
            .flatten()
            .flat_map(|archetype| self.archetypes[archetype.index()].entities.iter().copied())
            .collect()
    }

    /// How many entities have the component `id`, without collecting them.
    pub fn count_with(&self, id: ComponentId) -> usize {
        self.archetypes_with
            .get(id.index() as usize)
            .into_iter()
            .flatten()
            .map(|archetype| self.archetypes[archetype.index()].len())
            .sum()
    }

    /// How many archetypes the world has, and how many rows each holds, in creation order:
    /// the evidence a query's cost is judged by (Phase 26's baseline).
    pub fn archetype_rows(&self) -> Vec<(Vec<ComponentId>, usize)> {
        self.archetypes
            .iter()
            .map(|a| (a.components.to_vec(), a.len()))
            .collect()
    }

    /// The entities whose component `id` changed after `seen` and was not added after it, in
    /// entity order. Reads only the change ticks, archetype by archetype, so a Changed
    /// observer's look costs one pass over the ticks and a sort of only what changed.
    pub(crate) fn changed_since(&self, id: ComponentId, seen: u64) -> Vec<Entity> {
        let mut out = Vec::new();
        for archetype in &self.archetypes {
            let Some(column) = archetype.column(id) else {
                continue;
            };
            for (row, &entity) in archetype.entities.iter().enumerate() {
                let ticks = column.ticks(row);
                if ticks.changed > seen && ticks.added <= seen {
                    out.push(entity);
                }
            }
        }
        out.sort_unstable_by_key(|e| e.to_bits());
        out
    }

    // ----- Queries -----------------------------------------------------------------------

    /// Iterates over all entities matching `Q`, e.g. `world.query::<(&mut A, &B)>()`.
    ///
    /// Panics if `Q` would alias a component (e.g. `(&mut A, &A)`).
    pub fn query<Q: QueryData>(&mut self) -> QueryIter<'_, Q> {
        self.query_filtered::<Q, ()>()
    }

    /// Like [`World::query`], yielding only entities that also match the filter `F`,
    /// e.g. `world.query_filtered::<&mut A, (With<B>, Changed<C>)>()`.
    pub fn query_filtered<Q: QueryData, F: QueryFilter>(&mut self) -> QueryIter<'_, Q, F> {
        let ticks = self.ticks();
        // SAFETY: `&mut self` gives the iterator exclusive access for its lifetime.
        unsafe { QueryIter::new(&self.archetypes, &self.components, ticks) }
    }

    /// Like [`World::query`], for read-only queries on a shared world.
    pub fn query_ref<Q: ReadOnlyQueryData>(&self) -> QueryIter<'_, Q> {
        self.query_ref_filtered::<Q, ()>()
    }

    /// Like [`World::query_filtered`], for read-only queries on a shared world.
    pub fn query_ref_filtered<Q: ReadOnlyQueryData, F: QueryFilter>(&self) -> QueryIter<'_, Q, F> {
        // SAFETY: the query never writes (not even change ticks), so shared access is
        // sufficient.
        unsafe { QueryIter::new(&self.archetypes, &self.components, self.ticks()) }
    }

    /// Like [`World::query_ref_filtered`], with `Added` and `Changed` reporting what was
    /// stamped after `last_run` rather than after the world's
    /// [`last_change_tick`](World::last_change_tick): for code outside the schedule that keeps
    /// its own tick, such as a physics sync or a renderer caching what it worked out from the
    /// world. Pass the tick before the one you last looked at to see changes made in it too.
    pub fn query_ref_filtered_since<Q: ReadOnlyQueryData, F: QueryFilter>(
        &self,
        last_run: u64,
    ) -> QueryIter<'_, Q, F> {
        let ticks = Ticks {
            last_run,
            this_run: self.change_tick,
        };
        // SAFETY: as `query_ref_filtered`: the query never writes.
        unsafe { QueryIter::new(&self.archetypes, &self.components, ticks) }
    }

    // ----- Resources ---------------------------------------------------------------------

    /// Inserts a global resource, returning the previous value of that type.
    pub fn insert_resource<R: Send + Sync + 'static>(&mut self, resource: R) -> Option<R> {
        self.resources
            .insert(TypeId::of::<R>(), ResourceCell::new(Box::new(resource)))
            .map(|old| {
                *old.into_inner()
                    .downcast::<R>()
                    .expect("resource map is keyed by TypeId")
            })
    }

    pub fn remove_resource<R: Send + Sync + 'static>(&mut self) -> Option<R> {
        self.check_guard(TypeId::of::<R>());
        self.resources.remove(&TypeId::of::<R>()).map(|old| {
            *old.into_inner()
                .downcast::<R>()
                .expect("resource map is keyed by TypeId")
        })
    }

    pub fn resource<R: Send + Sync + 'static>(&self) -> Option<&R> {
        self.check_guard(TypeId::of::<R>());
        self.resources
            .get(&TypeId::of::<R>())
            .and_then(|r| r.get().downcast_ref())
    }

    pub fn resource_mut<R: Send + Sync + 'static>(&mut self) -> Option<&mut R> {
        self.check_guard(TypeId::of::<R>());
        self.resources
            .get_mut(&TypeId::of::<R>())
            .and_then(|r| r.get_mut().downcast_mut())
    }

    /// Whether the world has a resource of type `R`. Touches nothing, so a
    /// [`ResourceGuard`] never refuses it.
    pub fn contains_resource<R: Send + Sync + 'static>(&self) -> bool {
        self.resources.contains_key(&TypeId::of::<R>())
    }

    /// Puts a [`ResourceGuard`] in place, or takes it away with `None`, and gives back the one
    /// that was there. A schedule does this around each exclusive system. Only debug builds
    /// check it.
    pub fn set_resource_guard(&mut self, guard: Option<ResourceGuard>) -> Option<ResourceGuard> {
        std::mem::replace(&mut self.guard, guard)
    }

    #[inline]
    fn check_guard(&self, _id: TypeId) {
        #[cfg(debug_assertions)]
        if let Some(guard) = &self.guard {
            guard.check(_id);
        }
    }

    /// The cell a resource lives in, for [`SystemWorld`](crate::SystemWorld).
    pub(crate) fn resource_cell(&self, type_id: TypeId) -> Option<&ResourceCell> {
        self.resources.get(&type_id)
    }

    /// The archetypes and component registry, for code in this crate that builds queries
    /// from a shared borrow (see [`SystemWorld`](crate::SystemWorld)).
    pub(crate) fn tables(&self) -> (&[Archetype], &Components) {
        (&self.archetypes, &self.components)
    }

    // ----- Parallel systems ----------------------------------------------------------

    /// Pointer to a component value for writing, reached through a shared borrow of the world
    /// and stamped as changed at `tick`.
    ///
    /// # Safety
    /// The caller must hold exclusive access to component `id` on `entity` — which is what a
    /// [`SystemWorld`] whose declaration writes the component has.
    pub(crate) unsafe fn get_mut_by_id_shared(
        &self,
        entity: Entity,
        id: ComponentId,
        tick: u64,
    ) -> Option<NonNull<u8>> {
        let location = self.entities.location(entity)?;
        let column = self.archetypes[location.archetype.index()].column(id)?;
        // SAFETY: the row is in bounds for this column, and the ticks are `UnsafeCell`s, so
        // the caller's exclusive access to the component is enough to stamp this one.
        unsafe {
            (*column.ticks_ptr().add(location.row).as_ptr()).changed = tick;
        }
        Some(column.get_ptr(location.row))
    }

    /// A view of this world limited to `access`, for a system that declared what it touches.
    ///
    /// Takes `&mut self` because one view at a time is all a single caller can safely make;
    /// the schedule, which knows that several systems' accesses do not overlap, builds
    /// several at once through [`World::system_views`].
    pub fn system_view<'w>(&'w mut self, access: &'w Access, label: &'w str) -> SystemWorld<'w> {
        let ticks = self.ticks();
        // SAFETY: `&mut self` means nothing else can touch the world while the view lives.
        unsafe { SystemWorld::new(self, access, label, ticks) }
    }

    /// One view per `(access, label, ticks)`, for a set of systems the caller has already
    /// checked cannot conflict.
    ///
    /// # Safety
    /// No two of the given accesses may conflict ([`Access::conflicts_with`]), and none of the
    /// systems may change the world's structure while its view is alive — spawns, despawns,
    /// component changes and resource insertion go through the command queues instead.
    pub unsafe fn system_views<'w>(
        &'w mut self,
        systems: impl IntoIterator<Item = (&'w Access, &'w str, Ticks)>,
    ) -> Vec<SystemWorld<'w>> {
        let world: &'w World = self;
        systems
            .into_iter()
            .map(|(access, label, ticks)| {
                // SAFETY: the caller has established that the accesses are disjoint, so each
                // view reaches a part of the world no other view reaches.
                unsafe { SystemWorld::new(world, access, label, ticks) }
            })
            .collect()
    }

    /// Temporarily takes a resource out of the world so both can be borrowed mutably.
    ///
    /// Panics if the resource doesn't exist.
    pub fn resource_scope<R: Send + Sync + 'static, U>(
        &mut self,
        f: impl FnOnce(&mut World, &mut R) -> U,
    ) -> U {
        let mut resource = self
            .remove_resource::<R>()
            .unwrap_or_else(|| panic!("resource {} does not exist", std::any::type_name::<R>()));
        let result = f(self, &mut resource);
        self.insert_resource(resource);
        result
    }

    // ----- Non-Send resources -------------------------------------------------------------

    /// Inserts a resource that must stay on this thread (e.g. GPU or audio handles on
    /// the web), returning the previous value of that type.
    pub fn insert_non_send<R: 'static>(&mut self, resource: R) -> Option<R> {
        self.non_send
            .get_mut()
            .insert(TypeId::of::<R>(), Box::new(resource))
            .map(|old| {
                *old.downcast::<R>()
                    .expect("resource map is keyed by TypeId")
            })
    }

    pub fn remove_non_send<R: 'static>(&mut self) -> Option<R> {
        self.non_send
            .get_mut()
            .remove(&TypeId::of::<R>())
            .map(|old| {
                *old.downcast::<R>()
                    .expect("resource map is keyed by TypeId")
            })
    }

    pub fn non_send<R: 'static>(&self) -> Option<&R> {
        self.non_send
            .get()
            .get(&TypeId::of::<R>())
            .and_then(|r| r.downcast_ref())
    }

    pub fn non_send_mut<R: 'static>(&mut self) -> Option<&mut R> {
        self.non_send
            .get_mut()
            .get_mut(&TypeId::of::<R>())
            .and_then(|r| r.downcast_mut())
    }

    /// Like [`World::resource_scope`], for non-Send resources.
    ///
    /// Panics if the resource doesn't exist.
    pub fn non_send_scope<R: 'static, U>(&mut self, f: impl FnOnce(&mut World, &mut R) -> U) -> U {
        let mut resource = self
            .remove_non_send::<R>()
            .unwrap_or_else(|| panic!("resource {} does not exist", std::any::type_name::<R>()));
        let result = f(self, &mut resource);
        self.insert_non_send(resource);
        result
    }

    // ----- Archetype management ------------------------------------------------------

    fn archetype_for(&mut self, sorted: &[ComponentId]) -> ArchetypeId {
        if let Some(&id) = self.archetype_ids.get(sorted) {
            return id;
        }
        let columns = sorted
            .iter()
            .map(|&id| {
                let d = self.components.get(id).expect("component is registered");
                BlobVec::new(d.layout(), d.drop_fn())
            })
            .collect();
        let id = ArchetypeId(u32::try_from(self.archetypes.len()).expect("too many archetypes"));
        self.archetypes.push(Archetype::new(sorted.into(), columns));
        self.archetype_ids.insert(sorted.into(), id);
        for component in sorted {
            let index = component.index() as usize;
            if self.archetypes_with.len() <= index {
                self.archetypes_with.resize_with(index + 1, Vec::new);
            }
            self.archetypes_with[index].push(id);
        }
        id
    }

    fn add_edge(&mut self, from: ArchetypeId, component: ComponentId) -> ArchetypeId {
        if let Some(&to) = self.archetypes[from.index()].add_edges.get(&component) {
            return to;
        }
        let mut components = self.archetypes[from.index()].components.to_vec();
        components.push(component);
        components.sort_unstable();
        let to = self.archetype_for(&components);
        self.archetypes[from.index()]
            .add_edges
            .insert(component, to);
        self.archetypes[to.index()]
            .remove_edges
            .insert(component, from);
        to
    }

    fn remove_edge(&mut self, from: ArchetypeId, component: ComponentId) -> ArchetypeId {
        if let Some(&to) = self.archetypes[from.index()].remove_edges.get(&component) {
            return to;
        }
        let components: Vec<_> = self.archetypes[from.index()]
            .components
            .iter()
            .copied()
            .filter(|&c| c != component)
            .collect();
        let to = self.archetype_for(&components);
        self.archetypes[from.index()]
            .remove_edges
            .insert(component, to);
        self.archetypes[to.index()]
            .add_edges
            .insert(component, from);
        to
    }

    /// Moves an entity's row from its archetype to `target`.
    ///
    /// Components present in both are moved. The at most one component missing from
    /// `target` is moved into `removed_out` if given, otherwise dropped. `inserted`
    /// supplies the value for the at most one component that only `target` has.
    ///
    /// # Safety
    /// `target` must differ from the source by exactly the inserted or removed
    /// component; `inserted` must point to a valid value that ownership moves from;
    /// `removed_out` must be valid for writing the removed component.
    unsafe fn move_entity(
        &mut self,
        entity: Entity,
        location: EntityLocation,
        target: ArchetypeId,
        inserted: Option<(ComponentId, *const u8)>,
        removed_out: Option<*mut u8>,
    ) {
        let (src, dst) = two_mut(
            &mut self.archetypes,
            location.archetype.index(),
            target.index(),
        );
        for (i, id) in src.components.iter().enumerate() {
            let column = &mut src.columns[i];
            // SAFETY: the row is in bounds for every source column; destination columns
            // store the same component type; `removed_out` is valid (caller contract).
            unsafe {
                match (dst.column_index(*id), removed_out) {
                    (Some(j), _) => column.swap_remove_into(location.row, &mut dst.columns[j]),
                    (None, Some(out)) => {
                        column.swap_remove_into_ptr(location.row, out);
                    }
                    (None, None) => column.swap_remove_and_drop(location.row),
                }
            }
        }
        if let Some((id, ptr)) = inserted {
            let j = dst
                .column_index(id)
                .expect("target archetype has the inserted component");
            // SAFETY: `ptr` is a valid value of component `id` (caller contract).
            unsafe { dst.columns[j].push(ptr, self.change_tick) };
        }

        src.entities.swap_remove(location.row);
        if let Some(&moved) = src.entities.get(location.row) {
            self.entities.set_location(moved, location);
        }
        let row = dst.entities.len();
        dst.entities.push(entity);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype: target,
                row,
            },
        );
        debug_assert!(dst.columns.iter().all(|c| c.len() == dst.entities.len()));
    }
}

fn two_mut<T>(slice: &mut [T], a: usize, b: usize) -> (&mut T, &mut T) {
    assert_ne!(a, b);
    if a < b {
        let (left, right) = slice.split_at_mut(b);
        (&mut left[a], &mut right[0])
    } else {
        let (left, right) = slice.split_at_mut(a);
        (&mut right[0], &mut left[b])
    }
}
