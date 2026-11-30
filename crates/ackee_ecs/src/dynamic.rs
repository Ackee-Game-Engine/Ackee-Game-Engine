//! Queries built at run time from component ids (Phase 26).
//!
//! A typed query ([`QueryIter`](crate::QueryIter)) names its components as Rust types, which a
//! gameplay module on the other side of the C ABI cannot do. A [`DynamicQuery`] is the same walk
//! described as data: a list of [`DynamicTerm`]s, each a component id and what the query does with
//! it. It matches the archetypes a typed query with the same terms would, splits into the same
//! chunks at the same boundaries ([`DynamicIter::split`]), yields the same rows in the same order,
//! and stamps the same change ticks.
//!
//! What crosses the boundary is a **run**: a contiguous stretch of rows in one archetype that
//! pass the query's tick filters, handed over as the entities' slice and one raw column pointer
//! per fetched term ([`DynamicChunk::next_run`]). A chunk with no `Added` or `Changed` term is
//! one run; with them, it is as many runs as there are stretches of matching rows.
//!
//! ```
//! use ackee_ecs::{Component, DynamicQuery, DynamicTerm, TermAccess, World};
//!
//! struct Position(f32);
//! impl Component for Position {}
//! struct Velocity(f32);
//! impl Component for Velocity {}
//!
//! let mut world = World::new();
//! for i in 0..10 {
//!     world.spawn_bundle((Position(0.0), Velocity(i as f32)));
//! }
//! let position = world.component_id::<Position>().unwrap();
//! let velocity = world.component_id::<Velocity>().unwrap();
//! let mut query = DynamicQuery::new(vec![
//!     DynamicTerm::new(position, TermAccess::Write),
//!     DynamicTerm::new(velocity, TermAccess::Read),
//! ])
//! .unwrap();
//! let mut columns = Vec::new();
//! for mut chunk in world.query_dynamic(&mut query).split(4) {
//!     while let Some(run) = chunk.next_run(usize::MAX, &mut columns) {
//!         // SAFETY: the columns are `Position` and `Velocity`, `run.len` rows each.
//!         unsafe {
//!             let p = columns[0].cast::<Position>();
//!             let v = columns[1].cast::<Velocity>();
//!             for row in 0..run.len {
//!                 (*p.add(row)).0 += (*v.add(row)).0;
//!             }
//!         }
//!     }
//! }
//! let total: f32 = world.query_ref::<&Position>().map(|p| p.0).sum();
//! assert_eq!(total, 45.0);
//! ```

use std::fmt;
use std::marker::PhantomData;

use crate::archetype::Archetype;
use crate::change::{ComponentTicks, Ticks};
use crate::component::ComponentId;
use crate::entity::Entity;
use crate::query::Access;

/// What a [`DynamicTerm`] does with its component.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TermAccess {
    /// Fetches the column for reading (`&T`).
    Read,
    /// Fetches the column for writing (`&mut T`): every row handed out is stamped changed.
    Write,
    /// Fetches the column for writing without stamping anything; the walker says which rows it
    /// changed with [`DynamicChunk::mark_changed`]. For a system that writes conditionally,
    /// whose `Changed` readers should not see every row it visited.
    WriteMarked,
    /// Only entities that have the component (`With<T>`).
    With,
    /// Only entities that do not (`Without<T>`).
    Without,
    /// Only rows whose component was added since the walker last ran (`Added<T>`).
    Added,
    /// Only rows whose component was added or changed since then (`Changed<T>`).
    Changed,
}

impl TermAccess {
    /// Whether the term hands out a column pointer.
    pub fn fetches(self) -> bool {
        matches!(self, Self::Read | Self::Write | Self::WriteMarked)
    }

    /// Whether the term writes its column.
    pub fn writes(self) -> bool {
        matches!(self, Self::Write | Self::WriteMarked)
    }
}

/// One term of a [`DynamicQuery`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DynamicTerm {
    pub component: ComponentId,
    pub access: TermAccess,
}

impl DynamicTerm {
    pub fn new(component: ComponentId, access: TermAccess) -> Self {
        Self { component, access }
    }
}

/// Why a [`DynamicQuery`] was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DynamicQueryError {
    /// The component is written by one term and fetched by another, which would hand out two
    /// pointers to the same values, one of them mutable.
    Aliasing(ComponentId),
}

impl fmt::Display for DynamicQueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Aliasing(id) => write!(
                f,
                "component id {} is written by one term and fetched by another",
                id.index()
            ),
        }
    }
}

impl std::error::Error for DynamicQueryError {}

/// A query described as data: terms built from component ids at run time rather than from Rust
/// types, walked as chunks of raw columns.
///
/// It remembers which archetypes it matched, keyed by how many archetypes the world had when it
/// last looked: archetypes are only ever added, so a later walk checks only the new ones.
#[derive(Clone, Debug)]
pub struct DynamicQuery {
    terms: Vec<DynamicTerm>,
    /// Indices into `terms` of the terms that fetch a column, in term order.
    fetched: Vec<usize>,
    /// Indices into `terms` of the `Added` and `Changed` terms.
    filters: Vec<usize>,
    access: Access,
    /// Indices of the matching archetypes, in creation order.
    matched: Vec<usize>,
    /// How many of the world's archetypes `matched` has looked at.
    seen: usize,
}

impl DynamicQuery {
    /// A query over `terms`. Refused if a component is written by one term and fetched by
    /// another, as `(&mut A, &A)` is.
    pub fn new(terms: Vec<DynamicTerm>) -> Result<Self, DynamicQueryError> {
        for (i, term) in terms.iter().enumerate() {
            if !term.access.writes() {
                continue;
            }
            let aliased = terms.iter().enumerate().any(|(j, other)| {
                j != i && other.component == term.component && other.access.fetches()
            });
            if aliased {
                return Err(DynamicQueryError::Aliasing(term.component));
            }
        }
        let mut access = Access::default();
        for term in &terms {
            match term.access {
                TermAccess::Read | TermAccess::Added | TermAccess::Changed => {
                    access.read(term.component)
                }
                TermAccess::Write | TermAccess::WriteMarked => access.write(term.component),
                TermAccess::With | TermAccess::Without => {}
            }
        }
        let fetched = (0..terms.len())
            .filter(|&i| terms[i].access.fetches())
            .collect();
        let filters = (0..terms.len())
            .filter(|&i| matches!(terms[i].access, TermAccess::Added | TermAccess::Changed))
            .collect();
        Ok(Self {
            terms,
            fetched,
            filters,
            access,
            matched: Vec::new(),
            seen: 0,
        })
    }

    pub fn terms(&self) -> &[DynamicTerm] {
        &self.terms
    }

    /// The terms that hand out a column, in order: a run's `columns[i]` is the `i`th of these.
    pub fn fetched_terms(&self) -> impl Iterator<Item = DynamicTerm> + '_ {
        self.fetched.iter().map(|&i| self.terms[i])
    }

    /// How many columns a run hands out.
    pub fn fetched_count(&self) -> usize {
        self.fetched.len()
    }

    /// What the query reads and writes, as a system declares it: `Write` terms write, `Read`,
    /// `Added` and `Changed` terms read, and `With` and `Without` touch nothing per row.
    pub fn access(&self) -> &Access {
        &self.access
    }

    /// How many archetypes the cache holds as matching, for diagnostics.
    pub fn matched_archetypes(&self) -> usize {
        self.matched.len()
    }

    fn matches(&self, archetype: &Archetype) -> bool {
        self.terms.iter().all(|term| match term.access {
            TermAccess::Without => !archetype.has(term.component),
            _ => archetype.has(term.component),
        })
    }

    /// Looks at the archetypes added since the last walk.
    pub(crate) fn refresh(&mut self, archetypes: &[Archetype]) {
        if archetypes.len() < self.seen {
            // Another world: start again.
            self.reset_cache();
        }
        for (index, archetype) in archetypes.iter().enumerate().skip(self.seen) {
            if self.matches(archetype) {
                self.matched.push(index);
            }
        }
        self.seen = archetypes.len();
    }

    /// Brings the archetype cache up to date with `world`, for a walk through
    /// [`World::query_dynamic_unchecked`](crate::World::query_dynamic_unchecked), which takes
    /// the query shared.
    pub fn refresh_for(&mut self, world: &crate::World) {
        self.refresh(world.tables().0);
    }

    /// Whether the cache has seen exactly `archetypes` archetypes.
    pub(crate) fn is_fresh(&self, archetypes: usize) -> bool {
        self.seen == archetypes
    }

    /// Forgets the cache, for a world whose archetypes this query has not seen.
    pub fn reset_cache(&mut self) {
        self.matched.clear();
        self.seen = 0;
    }
}

/// A walk of a [`DynamicQuery`] over a world, from
/// [`World::query_dynamic`](crate::World::query_dynamic) or
/// [`SystemWorld::query_dynamic`](crate::SystemWorld::query_dynamic).
pub struct DynamicIter<'w> {
    archetypes: &'w [Archetype],
    query: &'w DynamicQuery,
    ticks: Ticks,
    /// A walk that writes holds the columns it writes exclusively for `'w`.
    _marker: PhantomData<&'w mut ()>,
}

impl<'w> DynamicIter<'w> {
    /// # Safety
    /// The caller must hold access to `archetypes` that covers the query's
    /// [`access`](DynamicQuery::access) for `'w`, and `query` must have been refreshed against
    /// these archetypes.
    pub(crate) unsafe fn new(
        archetypes: &'w [Archetype],
        query: &'w DynamicQuery,
        ticks: Ticks,
    ) -> Self {
        Self {
            archetypes,
            query,
            ticks,
            _marker: PhantomData,
        }
    }

    /// The tick window the walk runs with.
    pub fn ticks(&self) -> Ticks {
        self.ticks
    }

    /// The whole walk as one chunk per non-empty matching archetype.
    pub fn chunks(self) -> Vec<DynamicChunk<'w>> {
        self.split(usize::MAX)
    }

    /// Cuts the walk into chunks of at most `chunk_size` rows, at exactly the boundaries
    /// [`QueryIter::split`](crate::QueryIter::split) uses for the same archetypes: a chunk never
    /// spans two archetypes, and the chunks come in the order a serial walk visits them.
    pub fn split(self, chunk_size: usize) -> Vec<DynamicChunk<'w>> {
        let chunk_size = chunk_size.max(1);
        let mut chunks = Vec::new();
        // The typed split counts every matching archetype's rows towards the offset, in
        // creation order; the cache holds the same archetypes in the same order.
        let mut offset = 0;
        for &index in &self.query.matched {
            let archetype = &self.archetypes[index];
            let len = archetype.len();
            let mut start = 0;
            while start < len {
                let end = start.saturating_add(chunk_size).min(len);
                chunks.push(DynamicChunk {
                    archetype,
                    query: self.query,
                    ticks: self.ticks,
                    start,
                    row: start,
                    end,
                    offset: offset + start,
                    last_run: None,
                    _marker: PhantomData,
                });
                start = end;
            }
            offset += len;
        }
        chunks
    }

    /// Every entity the walk yields, in order, stamping write terms as it goes. For tests and
    /// tools; walkers that want columns use [`split`](Self::split).
    pub fn entities(self) -> Vec<Entity> {
        let mut out = Vec::new();
        let mut columns = Vec::new();
        for mut chunk in self.chunks() {
            while let Some(run) = chunk.next_run(usize::MAX, &mut columns) {
                out.extend_from_slice(run.entities);
            }
        }
        out
    }
}

impl fmt::Debug for DynamicIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicIter")
            .field("terms", &self.query.terms)
            .finish_non_exhaustive()
    }
}

/// A contiguous range of rows in one archetype, from [`DynamicIter::split`]. Walk it with
/// [`next_run`](Self::next_run).
pub struct DynamicChunk<'w> {
    archetype: &'w Archetype,
    query: &'w DynamicQuery,
    ticks: Ticks,
    /// The archetype row the chunk starts at.
    start: usize,
    /// The next row to look at.
    row: usize,
    end: usize,
    /// Where the chunk's first row sits in the whole walk, before filtering.
    offset: usize,
    /// The rows of the last run handed out, for `mark_changed`.
    last_run: Option<(usize, usize)>,
    _marker: PhantomData<&'w mut ()>,
}

// SAFETY: as `QueryChunk`: a chunk is a disjoint range of rows in one archetype, so a worker
// holding it reaches values and tick cells no other chunk of the split reaches, and the values
// are `Send + Sync` by the component contract.
unsafe impl Send for DynamicChunk<'_> {}

/// One run of a [`DynamicChunk`]: `len` consecutive rows that all pass the query's filters.
#[derive(Clone, Copy, Debug)]
pub struct DynamicRun<'w> {
    /// The run's entities, `len` of them.
    pub entities: &'w [Entity],
    /// The run's length in rows.
    pub len: usize,
    /// Where the run's first row sits in the whole walk, before filtering: the same index at
    /// any thread count, for seeds.
    pub offset: usize,
}

impl<'w> DynamicChunk<'w> {
    /// Where this chunk's first row sits in the whole walk, before filtering.
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Rows in the chunk, before the filters.
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn passes(&self, row: usize) -> bool {
        self.query.filters.iter().all(|&i| {
            let term = self.query.terms[i];
            let column = self
                .archetype
                .column(term.component)
                .expect("the archetype matches the query");
            let ticks = column.ticks(row);
            match term.access {
                TermAccess::Added => ticks.is_added(self.ticks.last_run),
                _ => ticks.is_changed(self.ticks.last_run),
            }
        })
    }

    /// The next stretch of at most `max_rows` consecutive rows that pass the filters, with one
    /// pointer per fetched term written to `columns` (cleared first), each pointing at the run's
    /// first row. `None` once the chunk is done.
    ///
    /// `Write` terms' rows are stamped changed as the run is handed out; `WriteMarked` terms'
    /// are not.
    pub fn next_run(
        &mut self,
        max_rows: usize,
        columns: &mut Vec<*mut u8>,
    ) -> Option<DynamicRun<'w>> {
        let max_rows = max_rows.max(1);
        while self.row < self.end && !self.passes(self.row) {
            self.row += 1;
        }
        if self.row >= self.end {
            self.last_run = None;
            return None;
        }
        let start = self.row;
        let mut end = start + 1;
        while end < self.end && end - start < max_rows && self.passes(end) {
            end += 1;
        }
        self.row = end;
        self.last_run = Some((start, end));
        columns.clear();
        for term in self.query.fetched_terms() {
            let column = self
                .archetype
                .column(term.component)
                .expect("the archetype matches the query");
            let base = column.data_ptr().as_ptr();
            // SAFETY: start < len, so the offset is inside the column's allocation (or zero for
            // a zero-sized type).
            columns.push(unsafe { base.add(start * column.item_size()) });
            if term.access == TermAccess::Write {
                let ticks = column.ticks_ptr();
                for row in start..end {
                    // SAFETY: row < len; the cells are `UnsafeCell`s and this chunk holds its
                    // rows exclusively.
                    unsafe { (*ticks.add(row).as_ptr()).changed = self.ticks.this_run };
                }
            }
        }
        Some(DynamicRun {
            entities: &self.archetype.entities[start..end],
            len: end - start,
            offset: self.offset + (start - self.start),
        })
    }

    /// Stamps rows `first..first + count` of the last run as changed, for the `term`th fetched
    /// term, which must write. Rows outside the run are ignored. Returns how many rows were
    /// stamped.
    pub fn mark_changed(&mut self, term: usize, first: usize, count: usize) -> usize {
        let Some((start, end)) = self.last_run else {
            return 0;
        };
        let Some(&term_index) = self.query.fetched.get(term) else {
            return 0;
        };
        let term = self.query.terms[term_index];
        if !term.access.writes() {
            return 0;
        }
        let column = self
            .archetype
            .column(term.component)
            .expect("the archetype matches the query");
        let from = start.saturating_add(first).min(end);
        let to = from.saturating_add(count).min(end);
        let ticks = column.ticks_ptr();
        for row in from..to {
            // SAFETY: as in `next_run`.
            unsafe { (*ticks.add(row).as_ptr()).changed = self.ticks.this_run };
        }
        to - from
    }

    /// The ticks of one row of the last run for the `term`th fetched term, for tests.
    pub fn ticks_of(&self, term: usize, row_in_run: usize) -> Option<ComponentTicks> {
        let (start, end) = self.last_run?;
        let term = self.query.terms[*self.query.fetched.get(term)?];
        let row = start + row_in_run;
        (row < end).then(|| {
            self.archetype
                .column(term.component)
                .expect("the archetype matches the query")
                .ticks(row)
        })
    }
}

/// Where a walk of a [`DynamicQuery`] through
/// [`World::query_dynamic_next_run`](crate::World::query_dynamic_next_run) has got to: for a
/// walker that may change the world between runs (a module's main-thread system), which must
/// not hold borrows into the world across them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DynamicCursor {
    /// Position in the query's matched archetypes.
    pub(crate) matched: usize,
    pub(crate) row: usize,
    /// How many rows of the walk came before this archetype, for runs' offsets.
    pub(crate) passed: usize,
    /// The archetype index and rows of the last run handed out.
    pub(crate) last: Option<(usize, usize, usize)>,
}

impl DynamicCursor {
    /// A cursor at the start of the walk.
    pub fn new() -> Self {
        Self::default()
    }
}

impl<'w> DynamicChunk<'w> {
    /// A chunk over rows `row..` of one archetype, for a cursor's step.
    pub(crate) fn at(
        archetype: &'w Archetype,
        query: &'w DynamicQuery,
        ticks: Ticks,
        row: usize,
        offset: usize,
    ) -> Self {
        Self {
            archetype,
            query,
            ticks,
            start: row,
            row,
            end: archetype.len(),
            offset,
            last_run: None,
            _marker: PhantomData,
        }
    }

    /// Where the walk has got to in this chunk's archetype.
    pub(crate) fn position(&self) -> usize {
        self.row
    }

    /// Restores the last run, for `mark_changed` through a cursor.
    pub(crate) fn set_last_run(&mut self, start: usize, end: usize) {
        self.last_run = Some((start, end.min(self.archetype.len())));
    }

    /// The archetype indices of a query's matches, for a cursor.
    pub(crate) fn matched(query: &DynamicQuery) -> &[usize] {
        &query.matched
    }
}

impl fmt::Debug for DynamicChunk<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DynamicChunk")
            .field("offset", &self.offset)
            .field("rows", &self.len())
            .finish_non_exhaustive()
    }
}
