//! Typed queries over archetypes.

use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;

use crate::archetype::Archetype;
use crate::component::{Component, ComponentId, Components};
use crate::entity::Entity;

/// Which components a query reads and writes, used to reject aliasing queries.
#[derive(Debug, Default)]
pub struct Access {
    reads: Vec<ComponentId>,
    writes: Vec<ComponentId>,
}

impl Access {
    fn read(&mut self, id: ComponentId) {
        self.reads.push(id);
    }

    fn write(&mut self, id: ComponentId) {
        self.writes.push(id);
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
    unsafe fn fetch(state: Self::State, archetype: &Archetype) -> Self::Fetch;

    /// # Safety
    /// `row` must be in bounds, and each row may be fetched at most once per iteration.
    unsafe fn item<'w>(fetch: &Self::Fetch, row: usize) -> Self::Item<'w>;
}

/// Marker for queries that only read, which can run on a shared `&World`.
///
/// # Safety
/// Implementors must not report any writes in `update_access`.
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
    unsafe fn fetch(state: ComponentId, archetype: &Archetype) -> NonNull<T> {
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

// SAFETY: writes component T only.
unsafe impl<T: Component> QueryData for &mut T {
    type Item<'w> = &'w mut T;
    type State = ComponentId;
    type Fetch = NonNull<T>;

    fn init_state(components: &Components) -> Option<ComponentId> {
        components.id_of::<T>()
    }
    fn update_access(state: ComponentId, access: &mut Access) {
        access.write(state);
    }
    fn matches(state: ComponentId, archetype: &Archetype) -> bool {
        archetype.has(state)
    }
    unsafe fn fetch(state: ComponentId, archetype: &Archetype) -> NonNull<T> {
        archetype
            .column(state)
            .expect("archetype matches query")
            .data_ptr()
            .cast()
    }
    unsafe fn item<'w>(fetch: &NonNull<T>, row: usize) -> &'w mut T {
        // SAFETY: row is in bounds, each row is yielded once, and access checks
        // guarantee no other reference to this component exists in the query.
        unsafe { fetch.add(row).as_mut() }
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
    unsafe fn fetch(state: Option<ComponentId>, archetype: &Archetype) -> Option<NonNull<T>> {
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
    unsafe fn fetch(_: (), archetype: &Archetype) -> NonNull<Entity> {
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
            unsafe fn fetch(state: Self::State, archetype: &Archetype) -> Self::Fetch {
                let ($($name,)*) = state;
                // SAFETY: the tuple matches, so every element matches.
                ($(unsafe { $name::fetch($name, archetype) },)*)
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

/// Iterator over all entities matching a query.
pub struct QueryIter<'w, Q: QueryData> {
    archetypes: &'w [Archetype],
    state: Option<Q::State>,
    next_archetype: usize,
    current: Option<(Q::Fetch, usize)>,
    row: usize,
    /// Mutable queries hold the world exclusively for `'w`.
    _marker: PhantomData<&'w mut ()>,
}

impl<'w, Q: QueryData> QueryIter<'w, Q> {
    /// # Safety
    /// If `Q` writes, the caller must have exclusive access to `archetypes` for `'w`.
    pub(crate) unsafe fn new(archetypes: &'w [Archetype], components: &Components) -> Self {
        let state = Q::init_state(components);
        if let Some(state) = state {
            let mut access = Access::default();
            Q::update_access(state, &mut access);
            access.assert_no_conflicts(std::any::type_name::<Q>());
        }
        Self {
            archetypes,
            state,
            next_archetype: 0,
            current: None,
            row: 0,
            _marker: PhantomData,
        }
    }
}

impl<'w, Q: QueryData> Iterator for QueryIter<'w, Q> {
    type Item = Q::Item<'w>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some((fetch, len)) = &self.current {
                if self.row < *len {
                    let row = self.row;
                    self.row += 1;
                    // SAFETY: row < archetype length, and each row is yielded once.
                    return Some(unsafe { Q::item(fetch, row) });
                }
            }
            let state = self.state?;
            let archetype = self.archetypes.get(self.next_archetype)?;
            self.next_archetype += 1;
            self.row = 0;
            self.current = (archetype.len() > 0 && Q::matches(state, archetype))
                // SAFETY: the archetype matches the query.
                .then(|| (unsafe { Q::fetch(state, archetype) }, archetype.len()));
        }
    }
}

impl<Q: QueryData> fmt::Debug for QueryIter<'_, Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryIter")
            .field("query", &std::any::type_name::<Q>())
            .finish_non_exhaustive()
    }
}
