//! Typed queries over archetypes, with optional filters.

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;

use crate::archetype::Archetype;
use crate::change::{ComponentTicks, Ticks};
use crate::component::{Component, ComponentId, Components};
use crate::entity::Entity;
use crate::world::DynamicResourceId;

/// What a query or a system reads and writes: components by id, resources by type.
///
/// A query builds one to reject aliasing within itself (`(&mut A, &A)`). A system declares one
/// through [`SystemAccess`](crate::SystemAccess), and the schedule compares declarations to
/// decide which systems may run at the same time.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Access {
    reads: Vec<ComponentId>,
    writes: Vec<ComponentId>,
    resource_reads: Vec<TypeId>,
    resource_writes: Vec<TypeId>,
    /// Resources described at run time (Phase 26), by id.
    dynamic_reads: Vec<DynamicResourceId>,
    dynamic_writes: Vec<DynamicResourceId>,
    /// Queues commands. Each system has its own queue, merged in run order, so this never
    /// makes two systems conflict.
    commands: bool,
    /// Takes the world whole: conflicts with everything, including another exclusive system.
    exclusive: bool,
}

impl Access {
    /// An access that conflicts with every other, which is what an undeclared system gets.
    pub fn exclusive() -> Self {
        Self {
            exclusive: true,
            ..Self::default()
        }
    }

    /// Records a read. Duplicates are kept: `assert_no_conflicts` uses them to catch a query
    /// that names the same component twice.
    pub fn read(&mut self, id: ComponentId) {
        self.reads.push(id);
    }

    pub fn write(&mut self, id: ComponentId) {
        self.writes.push(id);
    }

    pub fn resource_read(&mut self, resource: TypeId) {
        if !self.resource_reads.contains(&resource) {
            self.resource_reads.push(resource);
        }
    }

    pub fn resource_write(&mut self, resource: TypeId) {
        if !self.resource_writes.contains(&resource) {
            self.resource_writes.push(resource);
        }
    }

    /// Records a read of a dynamic resource.
    pub fn dynamic_resource_read(&mut self, resource: DynamicResourceId) {
        if !self.dynamic_reads.contains(&resource) {
            self.dynamic_reads.push(resource);
        }
    }

    /// Records a write of a dynamic resource.
    pub fn dynamic_resource_write(&mut self, resource: DynamicResourceId) {
        if !self.dynamic_writes.contains(&resource) {
            self.dynamic_writes.push(resource);
        }
    }

    pub fn allows_dynamic_read(&self, resource: DynamicResourceId) -> bool {
        self.exclusive
            || self.dynamic_reads.contains(&resource)
            || self.dynamic_writes.contains(&resource)
    }

    pub fn allows_dynamic_write(&self, resource: DynamicResourceId) -> bool {
        self.exclusive || self.dynamic_writes.contains(&resource)
    }

    /// Every dynamic resource read, in the order declared.
    pub fn dynamic_reads(&self) -> impl Iterator<Item = DynamicResourceId> + '_ {
        self.dynamic_reads.iter().copied()
    }

    /// Every dynamic resource written, in the order declared.
    pub fn dynamic_writes(&self) -> impl Iterator<Item = DynamicResourceId> + '_ {
        self.dynamic_writes.iter().copied()
    }

    /// Adds everything `other` reads and writes to this access.
    pub fn extend(&mut self, other: &Access) {
        for &id in &other.reads {
            if !self.reads.contains(&id) {
                self.reads.push(id);
            }
        }
        for &id in &other.writes {
            if !self.writes.contains(&id) {
                self.writes.push(id);
            }
        }
        for &id in &other.resource_reads {
            self.resource_read(id);
        }
        for &id in &other.resource_writes {
            self.resource_write(id);
        }
        for &id in &other.dynamic_reads {
            self.dynamic_resource_read(id);
        }
        for &id in &other.dynamic_writes {
            self.dynamic_resource_write(id);
        }
        self.commands |= other.commands;
        self.exclusive |= other.exclusive;
    }

    pub fn set_commands(&mut self) {
        self.commands = true;
    }

    pub fn set_exclusive(&mut self) {
        self.exclusive = true;
    }

    pub fn is_exclusive(&self) -> bool {
        self.exclusive
    }

    pub fn uses_commands(&self) -> bool {
        self.commands
    }

    /// May a holder of this access read component `id`? Writing it allows reading it.
    pub fn allows_read(&self, id: ComponentId) -> bool {
        self.exclusive || self.reads.contains(&id) || self.writes.contains(&id)
    }

    pub fn allows_write(&self, id: ComponentId) -> bool {
        self.exclusive || self.writes.contains(&id)
    }

    pub fn allows_resource_read(&self, resource: TypeId) -> bool {
        self.exclusive
            || self.resource_reads.contains(&resource)
            || self.resource_writes.contains(&resource)
    }

    pub fn allows_resource_write(&self, resource: TypeId) -> bool {
        self.exclusive || self.resource_writes.contains(&resource)
    }

    /// Whether two systems holding these accesses could see each other, and so must not run at
    /// the same time: either is exclusive, or one writes what the other touches.
    pub fn conflicts_with(&self, other: &Access) -> bool {
        if self.exclusive || other.exclusive {
            return true;
        }
        let component = self
            .writes
            .iter()
            .any(|w| other.writes.contains(w) || other.reads.contains(w))
            || other.writes.iter().any(|w| self.reads.contains(w));
        let resource = self
            .resource_writes
            .iter()
            .any(|w| other.resource_writes.contains(w) || other.resource_reads.contains(w))
            || other
                .resource_writes
                .iter()
                .any(|w| self.resource_reads.contains(w));
        let dynamic = self
            .dynamic_writes
            .iter()
            .any(|w| other.dynamic_writes.contains(w) || other.dynamic_reads.contains(w))
            || other
                .dynamic_writes
                .iter()
                .any(|w| self.dynamic_reads.contains(w));
        component || resource || dynamic
    }

    /// Drops a resource from this access, for a view that has handed that resource out
    /// separately and must not reach it again (see `SystemWorld::with_resource_mut`).
    pub fn forget_resource(&mut self, resource: TypeId) {
        self.resource_reads.retain(|r| *r != resource);
        self.resource_writes.retain(|r| *r != resource);
    }

    /// Every component read, in the order it was declared (duplicates included).
    pub fn reads(&self) -> impl Iterator<Item = ComponentId> + '_ {
        self.reads.iter().copied()
    }

    /// Every component written, in the order it was declared.
    pub fn writes(&self) -> impl Iterator<Item = ComponentId> + '_ {
        self.writes.iter().copied()
    }

    /// Every resource read, by type.
    pub fn resource_reads(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.resource_reads.iter().copied()
    }

    /// Every resource written, by type.
    pub fn resource_writes(&self) -> impl Iterator<Item = TypeId> + '_ {
        self.resource_writes.iter().copied()
    }

    /// Panics if a component is written twice, or written and read.
    fn assert_no_conflicts(&self, query_name: &str) {
        for (i, w) in self.writes.iter().enumerate() {
            if self.writes[i + 1..].contains(w) || self.reads.contains(w) {
                panic!(
                    "query `{query_name}` accesses component id {} mutably and also elsewhere; \
                     this would create aliasing references",
                    w.index()
                );
            }
        }
    }
}

/// Something that can be fetched per entity by a query: `&T`, `&mut T`,
/// `Option<&T>`, `Entity`, or a tuple of these.
///
/// # Safety
/// `update_access` must report every component that `item` reads or writes, and
/// `item` must only create references allowed by that access.
pub unsafe trait QueryData {
    type Item<'w>;
    type State: Copy;
    type Fetch: Copy;

    /// Returns `None` if the query can never match (a required component is unregistered).
    fn init_state(components: &Components) -> Option<Self::State>;
    fn update_access(state: Self::State, access: &mut Access);
    fn matches(state: Self::State, archetype: &Archetype) -> bool;

    /// # Safety
    /// `archetype` must match this query's state.
    unsafe fn fetch(state: Self::State, archetype: &Archetype, ticks: Ticks) -> Self::Fetch;

    /// # Safety
    /// `row` must be in bounds, and each row may be fetched at most once per iteration.
    unsafe fn item<'w>(fetch: &Self::Fetch, row: usize) -> Self::Item<'w>;
}

/// Marker for queries that only read, which can run on a shared `&World`.
///
/// # Safety
/// Implementors must not report any writes in `update_access`, and `item` must not
/// write change ticks.
pub unsafe trait ReadOnlyQueryData: QueryData {}

// SAFETY: reads component T only.
unsafe impl<T: Component> QueryData for &T {
    type Item<'w> = &'w T;
    type State = ComponentId;
    type Fetch = NonNull<T>;

    fn init_state(components: &Components) -> Option<ComponentId> {
        components.id_of::<T>()
    }
    fn update_access(state: ComponentId, access: &mut Access) {
        access.read(state);
    }
    fn matches(state: ComponentId, archetype: &Archetype) -> bool {
        archetype.has(state)
    }
    unsafe fn fetch(state: ComponentId, archetype: &Archetype, _: Ticks) -> NonNull<T> {
        archetype
            .column(state)
            .expect("archetype matches query")
            .data_ptr()
            .cast()
    }
    unsafe fn item<'w>(fetch: &NonNull<T>, row: usize) -> &'w T {
        // SAFETY: row is in bounds (caller contract) and the column stores `T`s.
        unsafe { fetch.add(row).as_ref() }
    }
}
// SAFETY: only reads.
unsafe impl<T: Component> ReadOnlyQueryData for &T {}

/// Fetch state of `&mut T`: the values, their ticks, and the tick to stamp.
#[doc(hidden)]
pub struct WriteFetch<T> {
    values: NonNull<T>,
    ticks: NonNull<ComponentTicks>,
    this_run: u64,
}

impl<T> Clone for WriteFetch<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for WriteFetch<T> {}

impl<T> fmt::Debug for WriteFetch<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WriteFetch").finish_non_exhaustive()
    }
}

// SAFETY: writes component T only (and its change ticks).
unsafe impl<T: Component> QueryData for &mut T {
    type Item<'w> = &'w mut T;
    type State = ComponentId;
    type Fetch = WriteFetch<T>;

    fn init_state(components: &Components) -> Option<ComponentId> {
        components.id_of::<T>()
    }
    fn update_access(state: ComponentId, access: &mut Access) {
        access.write(state);
    }
    fn matches(state: ComponentId, archetype: &Archetype) -> bool {
        archetype.has(state)
    }
    unsafe fn fetch(state: ComponentId, archetype: &Archetype, ticks: Ticks) -> WriteFetch<T> {
        let column = archetype.column(state).expect("archetype matches query");
        WriteFetch {
            values: column.data_ptr().cast(),
            ticks: column.ticks_ptr(),
            this_run: ticks.this_run,
        }
    }
    unsafe fn item<'w>(fetch: &WriteFetch<T>, row: usize) -> &'w mut T {
        // SAFETY: row is in bounds, each row is yielded once, and access checks
        // guarantee no other reference to this component exists in the query. The tick
        // cells are `UnsafeCell`s, so writing through the shared-derived pointer is sound.
        unsafe {
            (*fetch.ticks.add(row).as_ptr()).changed = fetch.this_run;
            fetch.values.add(row).as_mut()
        }
    }
}

// SAFETY: reads component T when present.
unsafe impl<T: Component> QueryData for Option<&T> {
    type Item<'w> = Option<&'w T>;
    type State = Option<ComponentId>;
    type Fetch = Option<NonNull<T>>;

    fn init_state(components: &Components) -> Option<Option<ComponentId>> {
        Some(components.id_of::<T>())
    }
    fn update_access(state: Option<ComponentId>, access: &mut Access) {
        if let Some(id) = state {
            access.read(id);
        }
    }
    fn matches(_: Option<ComponentId>, _: &Archetype) -> bool {
        true
    }
    unsafe fn fetch(
        state: Option<ComponentId>,
        archetype: &Archetype,
        _: Ticks,
    ) -> Option<NonNull<T>> {
        state
            .and_then(|id| archetype.column(id))
            .map(|c| c.data_ptr().cast())
    }
    unsafe fn item<'w>(fetch: &Option<NonNull<T>>, row: usize) -> Option<&'w T> {
        // SAFETY: row is in bounds and the column stores `T`s.
        fetch.map(|ptr| unsafe { ptr.add(row).as_ref() })
    }
}
// SAFETY: only reads.
unsafe impl<T: Component> ReadOnlyQueryData for Option<&T> {}

// SAFETY: accesses no components.
unsafe impl QueryData for Entity {
    type Item<'w> = Entity;
    type State = ();
    type Fetch = NonNull<Entity>;

    fn init_state(_: &Components) -> Option<()> {
        Some(())
    }
    fn update_access(_: (), _: &mut Access) {}
    fn matches(_: (), _: &Archetype) -> bool {
        true
    }
    unsafe fn fetch(_: (), archetype: &Archetype, _: Ticks) -> NonNull<Entity> {
        NonNull::from(archetype.entities.as_slice()).cast()
    }
    // `Self::Item<'w>` (not `Entity`) keeps `'w` early-bound, matching the trait.
    unsafe fn item<'w>(fetch: &NonNull<Entity>, row: usize) -> Self::Item<'w> {
        // SAFETY: row is in bounds of the archetype's entity list (caller contract).
        unsafe { *fetch.add(row).as_ptr() }
    }
}
// SAFETY: only reads.
unsafe impl ReadOnlyQueryData for Entity {}

macro_rules! impl_query_for_tuple {
    ($($name:ident),*) => {
        #[allow(non_snake_case, unused_variables, clippy::unused_unit)]
        // SAFETY: each element reports its own access; conflicts between elements
        // are rejected by `Access::assert_no_conflicts` before iteration.
        unsafe impl<$($name: QueryData),*> QueryData for ($($name,)*) {
            type Item<'w> = ($($name::Item<'w>,)*);
            type State = ($($name::State,)*);
            type Fetch = ($($name::Fetch,)*);

            fn init_state(components: &Components) -> Option<Self::State> {
                Some(($($name::init_state(components)?,)*))
            }
            fn update_access(state: Self::State, access: &mut Access) {
                let ($($name,)*) = state;
                $($name::update_access($name, access);)*
            }
            fn matches(state: Self::State, archetype: &Archetype) -> bool {
                let ($($name,)*) = state;
                true $(&& $name::matches($name, archetype))*
            }
            unsafe fn fetch(state: Self::State, archetype: &Archetype, ticks: Ticks) -> Self::Fetch {
                let ($($name,)*) = state;
                // SAFETY: the tuple matches, so every element matches.
                ($(unsafe { $name::fetch($name, archetype, ticks) },)*)
            }
            unsafe fn item<'w>(fetch: &Self::Fetch, row: usize) -> Self::Item<'w> {
                let ($($name,)*) = fetch;
                // SAFETY: forwarded caller contract.
                ($(unsafe { $name::item($name, row) },)*)
            }
        }
        // SAFETY: every element is read-only.
        unsafe impl<$($name: ReadOnlyQueryData),*> ReadOnlyQueryData for ($($name,)*) {}
    };
}

impl_query_for_tuple!(A);
impl_query_for_tuple!(A, B);
impl_query_for_tuple!(A, B, C);
impl_query_for_tuple!(A, B, C, D);
impl_query_for_tuple!(A, B, C, D, E);
impl_query_for_tuple!(A, B, C, D, E, F);
impl_query_for_tuple!(A, B, C, D, E, F, G);
impl_query_for_tuple!(A, B, C, D, E, F, G, H);

// ----- Filters ---------------------------------------------------------------------------

/// Narrows which entities a query yields without fetching anything: [`With`],
/// [`Without`], [`Added`], [`Changed`], or a tuple of these (all must match).
///
/// # Safety
/// `filter_row` must only read change ticks, and only for rows in bounds.
pub unsafe trait QueryFilter {
    type State: Copy;
    type Fetch: Copy;

    /// Returns `None` if the filter can never match.
    fn init_state(components: &Components) -> Option<Self::State>;

    /// Reports what the filter reads per row. Shape-only filters (`With`, `Without`) read
    /// nothing; the tick filters read the component's change ticks, which a system running
    /// beside one that writes that component would race, so they report a read.
    fn update_access(state: Self::State, access: &mut Access);

    fn matches(state: Self::State, archetype: &Archetype) -> bool;

    /// # Safety
    /// `archetype` must match this filter's state.
    unsafe fn fetch(state: Self::State, archetype: &Archetype, ticks: Ticks) -> Self::Fetch;

    /// # Safety
    /// `row` must be in bounds of the fetched archetype.
    unsafe fn filter_row(fetch: &Self::Fetch, row: usize) -> bool;
}

// SAFETY: matches everything and reads nothing.
unsafe impl QueryFilter for () {
    type State = ();
    type Fetch = ();

    fn init_state(_: &Components) -> Option<()> {
        Some(())
    }
    fn update_access(_: (), _: &mut Access) {}
    fn matches(_: (), _: &Archetype) -> bool {
        true
    }
    unsafe fn fetch(_: (), _: &Archetype, _: Ticks) {}
    unsafe fn filter_row(_: &(), _: usize) -> bool {
        true
    }
}

/// Matches entities that have component `T`, without fetching it.
pub struct With<T>(PhantomData<T>);

// SAFETY: archetype-level only; reads nothing per row.
unsafe impl<T: Component> QueryFilter for With<T> {
    type State = ComponentId;
    type Fetch = ();

    fn init_state(components: &Components) -> Option<ComponentId> {
        components.id_of::<T>()
    }
    fn update_access(_: ComponentId, _: &mut Access) {}
    fn matches(state: ComponentId, archetype: &Archetype) -> bool {
        archetype.has(state)
    }
    unsafe fn fetch(_: ComponentId, _: &Archetype, _: Ticks) {}
    unsafe fn filter_row(_: &(), _: usize) -> bool {
        true
    }
}

/// Matches entities that do not have component `T`.
pub struct Without<T>(PhantomData<T>);

// SAFETY: archetype-level only; reads nothing per row.
unsafe impl<T: Component> QueryFilter for Without<T> {
    type State = Option<ComponentId>;
    type Fetch = ();

    fn init_state(components: &Components) -> Option<Option<ComponentId>> {
        Some(components.id_of::<T>())
    }
    fn update_access(_: Option<ComponentId>, _: &mut Access) {}
    fn matches(state: Option<ComponentId>, archetype: &Archetype) -> bool {
        state.is_none_or(|id| !archetype.has(id))
    }
    unsafe fn fetch(_: Option<ComponentId>, _: &Archetype, _: Ticks) {}
    unsafe fn filter_row(_: &(), _: usize) -> bool {
        true
    }
}

/// Fetch state of the tick filters.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct TickFetch {
    ticks: NonNull<ComponentTicks>,
    last_run: u64,
}

/// Matches entities whose `T` was added since the system last ran.
pub struct Added<T>(PhantomData<T>);

// SAFETY: reads the change ticks of T for rows in bounds.
unsafe impl<T: Component> QueryFilter for Added<T> {
    type State = ComponentId;
    type Fetch = TickFetch;

    fn init_state(components: &Components) -> Option<ComponentId> {
        components.id_of::<T>()
    }
    fn update_access(state: ComponentId, access: &mut Access) {
        access.read(state);
    }
    fn matches(state: ComponentId, archetype: &Archetype) -> bool {
        archetype.has(state)
    }
    unsafe fn fetch(state: ComponentId, archetype: &Archetype, ticks: Ticks) -> TickFetch {
        let column = archetype.column(state).expect("archetype matches filter");
        TickFetch {
            ticks: column.ticks_ptr(),
            last_run: ticks.last_run,
        }
    }
    unsafe fn filter_row(fetch: &TickFetch, row: usize) -> bool {
        // SAFETY: row is in bounds (caller contract); the cell is copied out.
        unsafe { (*fetch.ticks.add(row).as_ptr()).is_added(fetch.last_run) }
    }
}

/// Matches entities whose `T` was added or mutably accessed since the system last ran.
pub struct Changed<T>(PhantomData<T>);

// SAFETY: reads the change ticks of T for rows in bounds.
unsafe impl<T: Component> QueryFilter for Changed<T> {
    type State = ComponentId;
    type Fetch = TickFetch;

    fn init_state(components: &Components) -> Option<ComponentId> {
        components.id_of::<T>()
    }
    fn update_access(state: ComponentId, access: &mut Access) {
        access.read(state);
    }
    fn matches(state: ComponentId, archetype: &Archetype) -> bool {
        archetype.has(state)
    }
    unsafe fn fetch(state: ComponentId, archetype: &Archetype, ticks: Ticks) -> TickFetch {
        let column = archetype.column(state).expect("archetype matches filter");
        TickFetch {
            ticks: column.ticks_ptr(),
            last_run: ticks.last_run,
        }
    }
    unsafe fn filter_row(fetch: &TickFetch, row: usize) -> bool {
        // SAFETY: row is in bounds (caller contract); the cell is copied out.
        unsafe { (*fetch.ticks.add(row).as_ptr()).is_changed(fetch.last_run) }
    }
}

macro_rules! impl_filter_for_tuple {
    ($($name:ident),*) => {
        #[allow(non_snake_case)]
        // SAFETY: forwards to each element.
        unsafe impl<$($name: QueryFilter),*> QueryFilter for ($($name,)*) {
            type State = ($($name::State,)*);
            type Fetch = ($($name::Fetch,)*);

            fn init_state(components: &Components) -> Option<Self::State> {
                Some(($($name::init_state(components)?,)*))
            }
            fn update_access(state: Self::State, access: &mut Access) {
                let ($($name,)*) = state;
                $($name::update_access($name, access);)*
            }
            fn matches(state: Self::State, archetype: &Archetype) -> bool {
                let ($($name,)*) = state;
                true $(&& $name::matches($name, archetype))*
            }
            unsafe fn fetch(state: Self::State, archetype: &Archetype, ticks: Ticks) -> Self::Fetch {
                let ($($name,)*) = state;
                // SAFETY: the tuple matches, so every element matches.
                ($(unsafe { $name::fetch($name, archetype, ticks) },)*)
            }
            unsafe fn filter_row(fetch: &Self::Fetch, row: usize) -> bool {
                let ($($name,)*) = fetch;
                // SAFETY: forwarded caller contract.
                true $(&& unsafe { $name::filter_row($name, row) })*
            }
        }
    };
}

impl_filter_for_tuple!(A);
impl_filter_for_tuple!(A, B);
impl_filter_for_tuple!(A, B, C);
impl_filter_for_tuple!(A, B, C, D);

macro_rules! impl_filter_debug {
    ($($name:ident),*) => {$(
        impl<T> fmt::Debug for $name<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "<{}>"), std::any::type_name::<T>())
            }
        }
    )*};
}

impl_filter_debug!(With, Without, Added, Changed);

// ----- Iteration -------------------------------------------------------------------------

/// Iterator over all entities matching a query and its filter.
pub struct QueryIter<'w, Q: QueryData, F: QueryFilter = ()> {
    archetypes: &'w [Archetype],
    state: Option<(Q::State, F::State)>,
    ticks: Ticks,
    next_archetype: usize,
    current: Option<(Q::Fetch, F::Fetch, usize)>,
    row: usize,
    /// Mutable queries hold the world exclusively for `'w`.
    _marker: PhantomData<&'w mut ()>,
}

impl<'w, Q: QueryData, F: QueryFilter> QueryIter<'w, Q, F> {
    /// # Safety
    /// If `Q` writes, the caller must have exclusive access to `archetypes` for `'w`.
    pub(crate) unsafe fn new(
        archetypes: &'w [Archetype],
        components: &Components,
        ticks: Ticks,
    ) -> Self {
        let state = Q::init_state(components).zip(F::init_state(components));
        if let Some((state, _)) = state {
            let mut access = Access::default();
            Q::update_access(state, &mut access);
            access.assert_no_conflicts(std::any::type_name::<Q>());
        }
        Self {
            archetypes,
            state,
            ticks,
            next_archetype: 0,
            current: None,
            row: 0,
            _marker: PhantomData,
        }
    }
}

impl<'w, Q: QueryData, F: QueryFilter> QueryIter<'w, Q, F> {
    /// Cuts the walk into chunks of at most `chunk_size` rows, for walking in parallel.
    ///
    /// A chunk never spans two archetypes, so it is a contiguous run of one table, and the
    /// chunks come back in exactly the order a serial walk would have visited them. Collect
    /// per chunk and concatenate and the result is what the serial walk would have built —
    /// which is what keeps screenshots byte-identical between thread counts.
    ///
    /// Panics if the walk has already started: split first, then iterate the chunks.
    pub fn split(self, chunk_size: usize) -> Vec<QueryChunk<'w, Q, F>> {
        assert!(
            self.current.is_none() && self.next_archetype == 0 && self.row == 0,
            "split a query before iterating it, not part way through"
        );
        let chunk_size = chunk_size.max(1);
        let mut chunks = Vec::new();
        let Some((state, filter_state)) = self.state else {
            return chunks;
        };
        let mut offset = 0;
        for archetype in self.archetypes {
            if archetype.len() == 0
                || !Q::matches(state, archetype)
                || !F::matches(filter_state, archetype)
            {
                continue;
            }
            let len = archetype.len();
            let mut start = 0;
            while start < len {
                let end = (start + chunk_size).min(len);
                chunks.push(QueryChunk {
                    archetype,
                    state,
                    filter_state,
                    ticks: self.ticks,
                    row: start,
                    end,
                    offset: offset + start,
                    fetched: None,
                    _marker: PhantomData,
                });
                start = end;
            }
            offset += len;
        }
        chunks
    }

    /// Walks the query in parallel, `body` once per chunk of at most `chunk_size` rows.
    ///
    /// Nothing is returned, so the chunks may finish in any order; use
    /// [`par_map`](Self::par_map) when the walk builds something.
    pub fn par_for_each(
        self,
        chunk_size: usize,
        body: impl Fn(QueryChunk<'w, Q, F>) + Send + Sync,
    ) {
        ackee_core::tasks::par_map(self.split(chunk_size), body);
    }

    /// Walks the query in parallel and returns one result per chunk, **in chunk order**.
    ///
    /// ```
    /// use ackee_ecs::{Component, Entity, World};
    ///
    /// struct Health(i32);
    /// impl Component for Health {}
    ///
    /// let mut world = World::new();
    /// for i in 0..1000 {
    ///     world.spawn_bundle(Health(i));
    /// }
    /// let per_chunk = world
    ///     .query::<&Health>()
    ///     .par_map(128, |chunk| chunk.map(|h| h.0 as i64).sum::<i64>());
    /// assert_eq!(per_chunk.iter().sum::<i64>(), (0..1000i64).sum::<i64>());
    /// ```
    pub fn par_map<R: Send>(
        self,
        chunk_size: usize,
        body: impl Fn(QueryChunk<'w, Q, F>) -> R + Send + Sync,
    ) -> Vec<R> {
        ackee_core::tasks::par_map(self.split(chunk_size), body)
    }
}

/// A contiguous run of rows in one archetype, produced by [`QueryIter::split`].
///
/// It yields the same items the whole walk would have yielded for those rows, filter and all.
pub struct QueryChunk<'w, Q: QueryData, F: QueryFilter = ()> {
    archetype: &'w Archetype,
    state: Q::State,
    filter_state: F::State,
    ticks: Ticks,
    row: usize,
    end: usize,
    /// Index of this chunk's first row in the whole walk, before filtering.
    offset: usize,
    fetched: Option<(Q::Fetch, F::Fetch)>,
    /// Chunks are disjoint row ranges, so each holds its own slice of the world exclusively.
    _marker: PhantomData<&'w mut ()>,
}

// SAFETY: a chunk is a disjoint range of rows in one archetype, so handing it to a worker
// hands over values and tick cells no other chunk of the split can reach. The values are
// `Send + Sync` themselves: Rust components through the `Component` bound, foreign components
// by the contract of `ComponentDescriptor::new_foreign` (the same reasoning as `BlobVec`).
unsafe impl<Q: QueryData, F: QueryFilter> Send for QueryChunk<'_, Q, F> {}

impl<Q: QueryData, F: QueryFilter> QueryChunk<'_, Q, F> {
    /// Where this chunk's first row sits in the whole walk, counting rows the filter would
    /// reject. Seeds and per-row indices taken from this are the same at any thread count.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Rows in this chunk, before the filter.
    pub fn len(&self) -> usize {
        self.end - self.row
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<'w, Q: QueryData, F: QueryFilter> Iterator for QueryChunk<'w, Q, F> {
    type Item = Q::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        let (fetch, filter) = self.fetched.get_or_insert_with(|| {
            // SAFETY: `split` only makes a chunk for an archetype that matches both the query
            // and the filter.
            unsafe {
                (
                    Q::fetch(self.state, self.archetype, self.ticks),
                    F::fetch(self.filter_state, self.archetype, self.ticks),
                )
            }
        });
        while self.row < self.end {
            let row = self.row;
            self.row += 1;
            // SAFETY: row < end <= archetype length.
            if unsafe { F::filter_row(filter, row) } {
                // SAFETY: row is in bounds, and each row belongs to exactly one chunk, so it
                // is yielded at most once across every chunk of the split.
                return Some(unsafe { Q::item(fetch, row) });
            }
        }
        None
    }
}

impl<Q: QueryData, F: QueryFilter> fmt::Debug for QueryChunk<'_, Q, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryChunk")
            .field("query", &std::any::type_name::<Q>())
            .field("offset", &self.offset)
            .field("rows", &self.len())
            .finish_non_exhaustive()
    }
}

impl<'w, Q: QueryData, F: QueryFilter> Iterator for QueryIter<'w, Q, F> {
    type Item = Q::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((fetch, filter, len)) = &self.current {
                while self.row < *len {
                    let row = self.row;
                    self.row += 1;
                    // SAFETY: row < archetype length.
                    if unsafe { F::filter_row(filter, row) } {
                        // SAFETY: row < archetype length, and each row is yielded at most once.
                        return Some(unsafe { Q::item(fetch, row) });
                    }
                }
            }
            let (state, filter_state) = self.state?;
            let archetype = self.archetypes.get(self.next_archetype)?;
            self.next_archetype += 1;
            self.row = 0;
            let matches = archetype.len() > 0
                && Q::matches(state, archetype)
                && F::matches(filter_state, archetype);
            self.current = matches.then(|| {
                // SAFETY: the archetype matches the query and the filter.
                unsafe {
                    (
                        Q::fetch(state, archetype, self.ticks),
                        F::fetch(filter_state, archetype, self.ticks),
                        archetype.len(),
                    )
                }
            });
        }
    }
}

impl<Q: QueryData, F: QueryFilter> fmt::Debug for QueryIter<'_, Q, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryIter")
            .field("query", &std::any::type_name::<Q>())
            .field("filter", &std::any::type_name::<F>())
            .finish_non_exhaustive()
    }
}
