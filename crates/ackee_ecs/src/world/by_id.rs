//! What the world does by component id rather than by Rust type (Phase 26): walking a
//! [`DynamicQuery`], spawning and inserting several components in one archetype move,
//! re-laying out a component type, and resources described at run time.
//!
//! These are what a gameplay module's data components and systems reach the ECS through, from
//! the far side of the C ABI, where there are no Rust types to name.

use std::alloc::{self, Layout};
use std::ptr::NonNull;

use super::World;
use crate::archetype::ArchetypeId;
use crate::blob_vec::DropFn;
use crate::change::Ticks;
use crate::component::ComponentId;
use crate::dynamic::{DynamicChunk, DynamicCursor, DynamicIter, DynamicQuery, DynamicRun};
use crate::entity::{Entity, EntityLocation};
use crate::error::EcsError;

/// How a re-layout turns one old value into one new one: called with the old value and room
/// for the new, it writes the new value and takes the old one over.
pub type MigrateFn<'a> = &'a mut dyn FnMut(*const u8, *mut u8);

/// Identifies a resource described at run time ([`World::insert_dynamic_resource`]).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct DynamicResourceId(u32);

impl DynamicResourceId {
    pub const fn index(self) -> u32 {
        self.0
    }

    /// The id with this index, for code that stores ids as numbers (the C ABI's handles).
    pub const fn from_index(index: u32) -> Self {
        Self(index)
    }
}

/// One resource described at run time: its bytes on the heap, with their layout.
pub(crate) struct DynamicResource {
    name: String,
    layout: Layout,
    data: NonNull<u8>,
    drop: Option<DropFn>,
}

// SAFETY: a dynamic resource holds plain values its inserter promised are `Send + Sync`
// (`insert_dynamic_resource`'s contract); it is reached mutably only through `&mut World` or a
// system view whose declaration writes it.
unsafe impl Send for DynamicResource {}
// SAFETY: as above.
unsafe impl Sync for DynamicResource {}

fn heap_layout(layout: Layout) -> Layout {
    Layout::from_size_align(layout.size().max(1), layout.align()).expect("a valid layout")
}

impl DynamicResource {
    /// # Safety
    /// `value` must point to a valid value of `layout`, whose ownership moves in.
    unsafe fn new(name: &str, layout: Layout, value: *const u8, drop: Option<DropFn>) -> Self {
        let heap = heap_layout(layout);
        // SAFETY: the heap layout has a non-zero size.
        let data = unsafe { alloc::alloc(heap) };
        let data = NonNull::new(data).unwrap_or_else(|| alloc::handle_alloc_error(heap));
        // SAFETY: the caller's value is `layout.size()` bytes; the allocation is at least that.
        unsafe { std::ptr::copy_nonoverlapping(value, data.as_ptr(), layout.size()) };
        Self {
            name: name.to_owned(),
            layout,
            data,
            drop,
        }
    }
}

impl Drop for DynamicResource {
    fn drop(&mut self) {
        if let Some(drop) = self.drop {
            // SAFETY: the value is live and dropped exactly once, here.
            unsafe { drop(self.data.as_ptr()) };
        }
        // SAFETY: allocated in `new` with this layout.
        unsafe { alloc::dealloc(self.data.as_ptr(), heap_layout(self.layout)) };
    }
}

impl World {
    // ----- Dynamic queries ------------------------------------------------------------------

    /// Walks a [`DynamicQuery`] over the whole world. The query's archetype cache is brought up
    /// to date first.
    pub fn query_dynamic<'w>(&'w mut self, query: &'w mut DynamicQuery) -> DynamicIter<'w> {
        query.refresh(&self.archetypes);
        let ticks = Ticks {
            last_run: self.last_change_tick,
            this_run: self.change_tick,
        };
        // SAFETY: `&mut self` gives the walk exclusive access to everything for `'w`.
        unsafe { DynamicIter::new(&self.archetypes, query, ticks) }
    }

    /// [`World::query_dynamic`] through a shared borrow, for a system view.
    ///
    /// # Safety
    /// The caller must hold access covering the query's declared access for `'w`.
    pub(crate) unsafe fn query_dynamic_shared<'w>(
        &'w self,
        query: &'w mut DynamicQuery,
        ticks: Ticks,
    ) -> DynamicIter<'w> {
        query.refresh(&self.archetypes);
        // SAFETY: the caller's contract.
        unsafe { DynamicIter::new(&self.archetypes, query, ticks) }
    }

    /// Walks a query whose cache is already up to date ([`DynamicQuery::refresh_for`]) through
    /// a shared borrow, with the tick window `ticks`: for walking one system's queries from
    /// several threads at once, each walker taking its own chunks.
    ///
    /// Panics if the query's cache is stale.
    ///
    /// # Safety
    /// For `'w`, the caller must hold access covering the query's
    /// [`access`](DynamicQuery::access): nothing else may write what it reads, or touch what it
    /// writes, and two walks of a query that writes must not hand out the same rows (split one
    /// walk into chunks and give each chunk to one walker).
    pub unsafe fn query_dynamic_unchecked<'w>(
        &'w self,
        query: &'w DynamicQuery,
        ticks: Ticks,
    ) -> DynamicIter<'w> {
        assert!(
            query.is_fresh(self.archetypes.len()),
            "a dynamic query was walked without refreshing it against this world"
        );
        // SAFETY: the caller's contract.
        unsafe { DynamicIter::new(&self.archetypes, query, ticks) }
    }

    /// The next run of a walk kept as a [`DynamicCursor`] rather than as borrowed chunks: each
    /// call looks the world up afresh, so the walker may change the world between calls (spawn,
    /// insert, despawn) without anything dangling. Rows that moved meanwhile may be visited
    /// twice or not at all; every row handed out is a live one. `None` once the walk is done.
    ///
    /// Panics if the query's cache is stale ([`DynamicQuery::refresh_for`]).
    ///
    /// # Safety
    /// As [`World::query_dynamic_unchecked`], for the duration of each call and the run's
    /// pointers' use: nothing else may touch what the query writes until the next call.
    pub unsafe fn query_dynamic_next_run<'w>(
        &'w self,
        query: &'w DynamicQuery,
        ticks: Ticks,
        cursor: &mut DynamicCursor,
        max_rows: usize,
        columns: &mut Vec<*mut u8>,
    ) -> Option<DynamicRun<'w>> {
        assert!(
            query.is_fresh(self.archetypes.len()),
            "a dynamic query was walked without refreshing it against this world"
        );
        let matched = DynamicChunk::matched(query);
        cursor.last = None;
        while let Some(&index) = matched.get(cursor.matched) {
            let archetype = &self.archetypes[index];
            if cursor.row < archetype.len() {
                let offset = cursor.passed + cursor.row;
                let mut chunk = DynamicChunk::at(archetype, query, ticks, cursor.row, offset);
                if let Some(run) = chunk.next_run(max_rows, columns) {
                    let end = chunk.position();
                    cursor.last = Some((index, end - run.len, end));
                    cursor.row = end;
                    return Some(run);
                }
            }
            cursor.passed += archetype.len();
            cursor.matched += 1;
            cursor.row = 0;
        }
        None
    }

    /// [`DynamicChunk::mark_changed`] for the last run a cursor handed out.
    ///
    /// # Safety
    /// As [`World::query_dynamic_next_run`].
    pub unsafe fn query_dynamic_mark_changed(
        &self,
        query: &DynamicQuery,
        ticks: Ticks,
        cursor: &DynamicCursor,
        term: usize,
        first: usize,
        count: usize,
    ) -> usize {
        let Some((index, start, end)) = cursor.last else {
            return 0;
        };
        let Some(archetype) = self.archetypes.get(index) else {
            return 0;
        };
        let mut chunk = DynamicChunk::at(archetype, query, ticks, start.min(archetype.len()), 0);
        chunk.set_last_run(start, end);
        chunk.mark_changed(term, first, count)
    }

    // ----- Several components in one move --------------------------------------------------

    fn check_ids(
        &self,
        components: &[(ComponentId, NonNull<u8>)],
    ) -> Result<Vec<ComponentId>, EcsError> {
        let mut sorted: Vec<ComponentId> = components.iter().map(|(id, _)| *id).collect();
        for &id in &sorted {
            if self.components.get(id).is_none() {
                return Err(EcsError::UnknownComponent(id));
            }
        }
        sorted.sort_unstable();
        if let Some(pair) = sorted.windows(2).find(|w| w[0] == w[1]) {
            return Err(EcsError::DuplicateComponent(pair[0]));
        }
        Ok(sorted)
    }

    /// Spawns an entity with the given components, moving each value's bytes in: one archetype
    /// and one row, however many components there are.
    ///
    /// # Safety
    /// Each pointer must point to a valid value of its component's type. On `Ok` every value's
    /// ownership moves into the world; on `Err` the caller keeps them all.
    pub unsafe fn spawn_by_ids(
        &mut self,
        components: &[(ComponentId, NonNull<u8>)],
    ) -> Result<Entity, EcsError> {
        let sorted = self.check_ids(components)?;
        let archetype_id = self.archetype_for(&sorted);
        let entity = self.entities.alloc();
        let tick = self.change_tick;
        let archetype = &mut self.archetypes[archetype_id.index()];
        let row = archetype.len();
        for &(id, value) in components {
            let column = archetype
                .column_index(id)
                .expect("the archetype has every component");
            // SAFETY: the caller's value is valid for this column, and moves in.
            unsafe { archetype.columns[column].push(value.as_ptr(), tick) };
        }
        archetype.entities.push(entity);
        self.entities.set_location(
            entity,
            EntityLocation {
                archetype: archetype_id,
                row,
            },
        );
        if self.reactive() {
            for &(id, _) in components {
                self.on_added(entity, id);
            }
        }
        Ok(entity)
    }

    /// Inserts several components on an entity in one archetype move. A component the entity
    /// already has is replaced (its old value dropped, its change tick stamped); the rest are
    /// added.
    ///
    /// # Safety
    /// As [`World::spawn_by_ids`].
    pub unsafe fn insert_by_ids(
        &mut self,
        entity: Entity,
        components: &[(ComponentId, NonNull<u8>)],
    ) -> Result<(), EcsError> {
        self.check_ids(components)?;
        let location = self
            .entities
            .location(entity)
            .ok_or(EcsError::NoSuchEntity(entity))?;
        let tick = self.change_tick;
        let source = &mut self.archetypes[location.archetype.index()];
        let mut added = Vec::new();
        for &(id, value) in components {
            match source.column_index(id) {
                Some(column) => {
                    // SAFETY: the row is in bounds and the value is valid for this column.
                    unsafe { source.columns[column].replace(location.row, value.as_ptr(), tick) };
                }
                None => added.push((id, value)),
            }
        }
        if added.is_empty() {
            return Ok(());
        }
        let mut target: Vec<ComponentId> = source.components.to_vec();
        target.extend(added.iter().map(|(id, _)| *id));
        target.sort_unstable();
        let target = self.archetype_for(&target);
        // SAFETY: `target` holds the source's components and the added ones; each added value is
        // valid for its column.
        unsafe { self.move_entity_adding(entity, location, target, &added) };
        if self.reactive() {
            for (id, _) in added {
                self.on_added(entity, id);
            }
        }
        Ok(())
    }

    /// Moves an entity's row to `target`, which has every source component and `added`'s.
    ///
    /// # Safety
    /// As above.
    unsafe fn move_entity_adding(
        &mut self,
        entity: Entity,
        location: EntityLocation,
        target: ArchetypeId,
        added: &[(ComponentId, NonNull<u8>)],
    ) {
        let tick = self.change_tick;
        let (src, dst) = super::two_mut(
            &mut self.archetypes,
            location.archetype.index(),
            target.index(),
        );
        for (i, id) in src.components.iter().enumerate() {
            let j = dst
                .column_index(*id)
                .expect("the target has every source component");
            // SAFETY: the row is in bounds; the destination column stores the same type.
            unsafe { src.columns[i].swap_remove_into(location.row, &mut dst.columns[j]) };
        }
        for &(id, value) in added {
            let j = dst
                .column_index(id)
                .expect("the target has every added component");
            // SAFETY: the caller's value is valid for this column, and moves in.
            unsafe { dst.columns[j].push(value.as_ptr(), tick) };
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

    // ----- Re-layout --------------------------------------------------------------------------

    /// Gives the foreign component `id` a new layout and destructor, moving every value of it
    /// in every archetype through `migrate`. The id, the entities, their rows, and every row's
    /// added and changed ticks are kept. Returns how many values were migrated.
    ///
    /// A hot reload that adds a field to a module's data component comes here: the old bytes
    /// are read by field name and type into the new layout.
    ///
    /// # Safety
    /// `migrate` must, for each value, write a valid value of the new layout at its second
    /// argument and take over the old value at its first (the old destructor is not called).
    /// `drop`, if any, must destroy one value of the new layout without unwinding, and values of
    /// the new layout must be movable by copying their bytes and safe to share between threads.
    pub unsafe fn relayout_component(
        &mut self,
        id: ComponentId,
        layout: Layout,
        drop: Option<DropFn>,
        migrate: MigrateFn<'_>,
    ) -> Result<usize, EcsError> {
        self.components.set_layout(id, layout, drop)?;
        let mut moved = 0;
        let archetypes = self
            .archetypes_with
            .get(id.index() as usize)
            .cloned()
            .unwrap_or_default();
        for archetype in archetypes {
            let archetype = &mut self.archetypes[archetype.index()];
            let column = archetype
                .column_index(id)
                .expect("the index lists archetypes that have the component");
            moved += archetype.columns[column].len();
            // SAFETY: the caller's contract for `migrate` and `drop`.
            let fresh = unsafe { archetype.columns[column].relayout(layout, drop, migrate) };
            archetype.columns[column] = fresh;
        }
        Ok(moved)
    }

    // ----- Dynamic resources ------------------------------------------------------------------

    /// Inserts a resource described at run time under `name`, moving the value's bytes in, and
    /// returns its id. A resource already under that name keeps its id: its old value is
    /// dropped and replaced, which needs the same layout (re-lay it out first otherwise).
    ///
    /// # Safety
    /// `value` must point to a valid value of `layout`, whose ownership moves into the world on
    /// `Ok`. `drop`, if any, must destroy one such value without unwinding. The value must be
    /// safe to send to and share between threads.
    pub unsafe fn insert_dynamic_resource(
        &mut self,
        name: &str,
        layout: Layout,
        value: *const u8,
        drop: Option<DropFn>,
    ) -> Result<DynamicResourceId, EcsError> {
        if let Some(&id) = self.dynamic_resource_ids.get(name) {
            let slot = &mut self.dynamic_resources[id.0 as usize];
            if let Some(existing) = slot
                && existing.layout != layout
            {
                return Err(EcsError::ResourceLayoutMismatch(name.to_owned()));
            }
            // SAFETY: the caller's contract.
            *slot = Some(unsafe { DynamicResource::new(name, layout, value, drop) });
            return Ok(id);
        }
        let id = DynamicResourceId(
            u32::try_from(self.dynamic_resources.len()).expect("too many dynamic resources"),
        );
        // SAFETY: the caller's contract.
        self.dynamic_resources.push(Some(unsafe {
            DynamicResource::new(name, layout, value, drop)
        }));
        self.dynamic_resource_ids.insert(name.to_owned(), id);
        Ok(id)
    }

    /// The id of the dynamic resource `name`, whether or not it holds a value now.
    pub fn dynamic_resource_id(&self, name: &str) -> Option<DynamicResourceId> {
        self.dynamic_resource_ids.get(name).copied()
    }

    /// The dynamic resources that hold a value, in id order, with their names.
    pub fn dynamic_resources(&self) -> Vec<(DynamicResourceId, &str)> {
        self.dynamic_resources
            .iter()
            .enumerate()
            .filter_map(|(i, r)| Some((DynamicResourceId(i as u32), r.as_ref()?.name.as_str())))
            .collect()
    }

    /// The layout of a dynamic resource's value, if it holds one.
    pub fn dynamic_resource_layout(&self, id: DynamicResourceId) -> Option<Layout> {
        Some(self.dynamic_resources.get(id.0 as usize)?.as_ref()?.layout)
    }

    /// Pointer to a dynamic resource's value, for reading. Valid until the world is next
    /// mutated.
    pub fn dynamic_resource(&self, id: DynamicResourceId) -> Option<NonNull<u8>> {
        Some(self.dynamic_resources.get(id.0 as usize)?.as_ref()?.data)
    }

    /// Pointer to a dynamic resource's value, for writing. Valid until the world is next
    /// mutated.
    pub fn dynamic_resource_mut(&mut self, id: DynamicResourceId) -> Option<NonNull<u8>> {
        Some(self.dynamic_resources.get(id.0 as usize)?.as_ref()?.data)
    }

    /// Drops a dynamic resource's value. Its id and name stay reserved for when it returns.
    pub fn remove_dynamic_resource(&mut self, id: DynamicResourceId) -> bool {
        self.dynamic_resources
            .get_mut(id.0 as usize)
            .and_then(Option::take)
            .is_some()
    }

    /// Gives a dynamic resource a new layout through `migrate`, as
    /// [`World::relayout_component`] does for a component.
    ///
    /// # Safety
    /// As [`World::relayout_component`].
    pub unsafe fn relayout_dynamic_resource(
        &mut self,
        id: DynamicResourceId,
        layout: Layout,
        drop: Option<DropFn>,
        migrate: MigrateFn<'_>,
    ) -> Result<(), EcsError> {
        let Some(slot) = self.dynamic_resources.get_mut(id.0 as usize) else {
            return Err(EcsError::NoSuchResource(id.0));
        };
        let Some(old) = slot.take() else {
            return Err(EcsError::NoSuchResource(id.0));
        };
        let heap = heap_layout(layout);
        // SAFETY: a non-zero size.
        let fresh = unsafe { alloc::alloc_zeroed(heap) };
        let fresh = NonNull::new(fresh).unwrap_or_else(|| alloc::handle_alloc_error(heap));
        migrate(old.data.as_ptr(), fresh.as_ptr());
        // The old value was taken over by `migrate`: free its memory without dropping it.
        let mut old = old;
        let name = std::mem::take(&mut old.name);
        let old = std::mem::ManuallyDrop::new(old);
        // SAFETY: allocated by `DynamicResource::new` with this layout.
        unsafe { alloc::dealloc(old.data.as_ptr(), heap_layout(old.layout)) };
        *slot = Some(DynamicResource {
            name,
            layout,
            data: fresh,
            drop,
        });
        Ok(())
    }

    /// The dynamic resource's storage, for a system view.
    pub(crate) fn dynamic_resource_ptr(&self, id: DynamicResourceId) -> Option<NonNull<u8>> {
        self.dynamic_resource(id)
    }
}
