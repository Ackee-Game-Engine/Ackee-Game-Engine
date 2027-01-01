//! Data components, module resources and systems (ABI 1.52, Phase 26): the second way to write
//! gameplay, beside behaviours.
//!
//! A **data component** is plain data the engine stores in its own columns, with no object and
//! no callbacks. A **system** is an ordinary function whose parameters say what it reads and
//! writes; the engine runs it beside its own systems, handing it runs of rows at a time.
//!
//! ```ignore
//! use ackee::prelude::*;
//!
//! #[derive(Data, Clone, Copy, Default)]
//! #[repr(C)]
//! pub struct Velocity {
//!     pub value: Vec3,
//! }
//!
//! #[system(stage = fixed_update)]
//! fn integrate(ctx: &SystemCtx, mut movers: Query<(&mut Transform, &Velocity)>) {
//!     let dt = ctx.delta_seconds();
//!     for (transform, velocity) in movers.iter() {
//!         transform.translation += velocity.value * dt;
//!     }
//! }
//!
//! ackee::module!("my_game", [], data: [Velocity], systems: [integrate]);
//! ```
//!
//! What a system declares is all it can reach, and the declaration is generated from its
//! signature, so the two cannot drift apart. These do not compile:
//!
//! ```compile_fail
//! # use ackee::prelude::*;
//! #[derive(Data, Default)]
//! #[repr(C)]
//! struct Named { label: AString } // not `Copy`: text belongs in a behaviour
//! ```
//!
//! ```compile_fail
//! # use ackee::prelude::*;
//! #[derive(Data, Clone, Copy, Default)]
//! struct Loose { x: f32 } // no `#[repr(C)]`
//! ```
//!
//! ```compile_fail
//! # use ackee::prelude::*;
//! # #[derive(Data, Clone, Copy, Default)] #[repr(C)] struct Health { hp: f32 }
//! #[system]
//! fn heal(mut a: Query<&mut Health>, b: Query<&Health>) {} // two terms alias one write
//! ```
//!
//! ```compile_fail
//! # use ackee::prelude::*;
//! # #[derive(Data, Clone, Copy, Default)] #[repr(C)] struct Health { hp: f32 }
//! #[system]
//! fn score(total: Res<Health>) {} // `Health` is a data component, not a resource
//! ```
//!
//! ```compile_fail
//! # use ackee::prelude::*;
//! #[system]
//! fn pin(mut parents: Query<&mut Parent>) {} // `Parent` is read only
//! ```

use std::ffi::{CStr, c_void};
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use ackee_script_api::*;

use crate::__private::{FieldExt, FieldInfo, TypeRegistry};
use crate::{Context, Entity, Transform, Vec2};

/// Plain data stored in the engine's columns. Derive it: `#[derive(Data, Clone, Copy,
/// Default)]` on a `#[repr(C)]` struct with named fields.
///
/// Every field is reflected, so data components appear in scenes, prefabs, saves and the
/// inspector by name; `#[property(...)]` on a field gives it the same options a behaviour's
/// properties take. The engine refuses at load a field that owns memory (a string, a dynamic
/// array, an asset path); `Copy` already keeps most of them out.
///
/// # Safety
/// `FIELDS` must describe the type's layout, which must be `#[repr(C)]`; the derive does both.
pub unsafe trait Data: Copy + Default + 'static {
    /// The type's name, as the engine addresses it (`module.Name`).
    const NAME: &'static CStr;
    const FIELDS: &'static [FieldInfo];
    const FIELD_EXTS: &'static [FieldExt];
    /// Adds the enums and structs the fields use.
    fn register_types(_types: &mut TypeRegistry) {}
}

/// A plain-data singleton a module declares: `#[derive(Resource, Clone, Copy, Default)]`, under
/// the same rules as [`Data`]. Systems reach it with [`Res`] and [`ResMut`], behaviours with
/// [`Context::resource`]; it is reflected in the editor and saved with the game.
///
/// # Safety
/// As [`Data`].
pub unsafe trait Resource: Copy + Default + 'static {
    const NAME: &'static CStr;
    const FIELDS: &'static [FieldInfo];
    const FIELD_EXTS: &'static [FieldExt];
    /// `#[resource(replicated)]`: a server sends the whole value to its clients.
    const REPLICATED: bool = false;
    /// `#[resource(persistent)]`: kept across scene changes; without it a scene change resets
    /// the resource to its defaults.
    const PERSISTENT: bool = false;
    fn register_types(_types: &mut TypeRegistry) {}
}

/// A component a query term can name: every [`Data`] type, and the engine's [`Transform`],
/// [`GlobalTransform`] and [`Parent`].
///
/// # Safety
/// `TERM` must name a component whose column holds values laid out as `Self`.
pub unsafe trait Term: Copy + 'static {
    const TERM: &'static str;
    /// Whether a system may write it.
    const WRITABLE: bool;
}

const fn c_name(name: &'static CStr) -> &'static str {
    match core::str::from_utf8(name.to_bytes()) {
        Ok(text) => text,
        Err(_) => panic!("a data component's name must be UTF-8"),
    }
}

// SAFETY: a data component's column holds values of its own layout.
unsafe impl<T: Data> Term for T {
    const TERM: &'static str = c_name(T::NAME);
    const WRITABLE: bool = true;
}

/// The engine's world-space transform of an entity, as of the last propagation (read only in a
/// query).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GlobalTransform(pub Transform);

/// The entity an entity's transform is relative to (read only in a query; parenting stays with
/// the hierarchy calls).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Parent(pub Entity);

// SAFETY: the engine's `Transform` is `repr(C)` with the same fields (asserted below).
unsafe impl Term for Transform {
    const TERM: &'static str = "Transform";
    const WRITABLE: bool = true;
}
// SAFETY: `GlobalTransform` is a transparent `Transform`.
unsafe impl Term for GlobalTransform {
    const TERM: &'static str = "GlobalTransform";
    const WRITABLE: bool = false;
}
// SAFETY: `Parent` is a transparent `Entity`, which is a transparent `AckeeEntity`.
unsafe impl Term for Parent {
    const TERM: &'static str = "Parent";
    const WRITABLE: bool = false;
}

/// One agent of a crowd that walks, as the engine keeps it (Phase 67a): `AckeeCrowdAgentData`,
/// the query term `"CrowdAgent"`. ([`crate::CrowdAgent`] is what `crowd_agent` reads of one.)
/// Places are on the crowd entity's ground plane, x and z relative to it.
///
/// Write `goal` (or `position`, to move it) and the crowd's next step takes it. The engine owns
/// `crowd` and `slot`, and rewrites `velocity`, `band` and `arrived` every step. Agents are made
/// and removed with the crowd calls (`crowd_agent_add`, `crowd_agent_remove`), never with
/// [`Commands`], so this is not [`Spawnable`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdAgentData {
    /// The crowd's entity.
    pub crowd: Entity,
    pub position: Vec2,
    pub velocity: Vec2,
    pub goal: Vec2,
    pub radius: f32,
    /// The agent's id in its crowd.
    pub slot: u32,
    /// 0 near, 1 mid, 2 far.
    pub band: u32,
    /// 1 when within arrival distance of its goal.
    pub arrived: u32,
}

// SAFETY: laid out as `AckeeCrowdAgentData` (asserted below).
unsafe impl Term for CrowdAgentData {
    const TERM: &'static str = "CrowdAgent";
    const WRITABLE: bool = true;
}

const _: () = {
    assert!(size_of::<CrowdAgentData>() == size_of::<AckeeCrowdAgentData>());
    assert!(
        std::mem::offset_of!(CrowdAgentData, position)
            == std::mem::offset_of!(AckeeCrowdAgentData, position)
    );
    assert!(
        std::mem::offset_of!(CrowdAgentData, goal)
            == std::mem::offset_of!(AckeeCrowdAgentData, goal)
    );
    assert!(
        std::mem::offset_of!(CrowdAgentData, arrived)
            == std::mem::offset_of!(AckeeCrowdAgentData, arrived)
    );
};

const _: () = {
    assert!(size_of::<Transform>() == size_of::<AckeeTransformData>());
    assert!(
        std::mem::offset_of!(Transform, rotation)
            == std::mem::offset_of!(AckeeTransformData, rotation)
    );
    assert!(
        std::mem::offset_of!(Transform, scale) == std::mem::offset_of!(AckeeTransformData, scale)
    );
    assert!(size_of::<Entity>() == size_of::<AckeeEntity>());
};

/// One term of a declaration: the component's name and its `ACKEE_TERM_*` access.
pub type TermDecl = (&'static str, u32);

/// What a query fetches per row: `&T`, `&mut T`, [`Marked<T>`], [`Entity`], or a tuple of these.
///
/// # Safety
/// `terms` must push one fetching term per column `fetch` reads, in order.
pub unsafe trait QueryData {
    type Item<'q>;
    /// How many columns the item reads.
    const COLUMNS: usize;
    /// Evaluating it fails the build for a term the query may not have (a write to a read-only
    /// engine component). `#[system]` evaluates it for each query, so the error comes whether
    /// or not anything calls the system.
    const CHECK: () = ();
    fn terms(out: &mut Vec<TermDecl>);
    /// # Safety
    /// `chunk` must be a run of this query, `row < chunk.count`, and `column` this item's first.
    unsafe fn fetch<'q>(chunk: &Run, column: usize, row: usize) -> Self::Item<'q>;
}

/// A run of rows, as the engine handed it over.
#[derive(Clone, Copy)]
pub struct Run {
    raw: AckeeChunk,
    host: *mut c_void,
    query: u32,
}

impl Run {
    fn column<T>(&self, index: usize) -> *mut T {
        // SAFETY: the engine hands one pointer per fetched term; `index` is in range by the
        // query's declaration.
        unsafe { (*self.raw.columns.add(index)).cast::<T>() }
    }

    /// How many rows the run has.
    pub fn len(&self) -> usize {
        self.raw.count as usize
    }

    pub fn is_empty(&self) -> bool {
        self.raw.count == 0
    }

    /// The run's entities.
    pub fn entities(&self) -> &[Entity] {
        if self.raw.count == 0 {
            return &[];
        }
        // SAFETY: the engine hands `count` entities, valid until the next call for this query;
        // `Entity` is a transparent `AckeeEntity`.
        unsafe { std::slice::from_raw_parts(self.raw.entities.cast::<Entity>(), self.len()) }
    }

    /// Where the run's first row sits in the whole walk: the same at any thread count, so a
    /// seed made from it is too.
    pub fn offset(&self) -> u64 {
        self.raw.offset
    }
}

// SAFETY: reads one column of `T`s.
unsafe impl<T: Term> QueryData for &T {
    type Item<'q> = &'q T;
    const COLUMNS: usize = 1;
    fn terms(out: &mut Vec<TermDecl>) {
        out.push((T::TERM, ACKEE_TERM_READ));
    }
    unsafe fn fetch<'q>(chunk: &Run, column: usize, row: usize) -> &'q T {
        // SAFETY: caller contract.
        unsafe { &*chunk.column::<T>(column).add(row) }
    }
}

// SAFETY: writes one column of `T`s, which the engine stamps as changed.
unsafe impl<T: Term> QueryData for &mut T {
    type Item<'q> = &'q mut T;
    const COLUMNS: usize = 1;
    const CHECK: () = assert!(T::WRITABLE, "this engine component is read only in a query");
    fn terms(out: &mut Vec<TermDecl>) {
        const { assert!(T::WRITABLE, "this engine component is read only in a query") };
        out.push((T::TERM, ACKEE_TERM_WRITE));
    }
    unsafe fn fetch<'q>(chunk: &Run, column: usize, row: usize) -> &'q mut T {
        // SAFETY: caller contract; each row is handed out once.
        unsafe { &mut *chunk.column::<T>(column).add(row) }
    }
}

// SAFETY: fetches no column.
unsafe impl QueryData for Entity {
    type Item<'q> = Entity;
    const COLUMNS: usize = 0;
    fn terms(_: &mut Vec<TermDecl>) {}
    unsafe fn fetch<'q>(chunk: &Run, _: usize, row: usize) -> Self::Item<'q> {
        chunk.entities()[row]
    }
}

/// A write that only counts as a change when it happens: `Marked<T>` in a query yields a
/// [`Mut<T>`], which stamps its row changed the first time it is written through, so
/// `Changed<T>` sees only the rows a system actually changed.
pub struct Marked<T>(PhantomData<T>);

/// One row of a [`Marked<T>`] term.
pub struct Mut<'q, T> {
    value: &'q mut T,
    run: Run,
    column: u32,
    row: u32,
    marked: bool,
}

impl<T> Deref for Mut<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> DerefMut for Mut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        if !self.marked {
            self.marked = true;
            if let Some(api) = crate::context::api_table() {
                // SAFETY: the host pointer of the running system, the run it gave.
                unsafe {
                    (api.system_mark_changed)(
                        self.run.host,
                        self.run.query,
                        self.column,
                        self.row,
                        1,
                    )
                };
            }
        }
        self.value
    }
}

// SAFETY: writes one column of `T`s, stamping rows as written.
unsafe impl<T: Term> QueryData for Marked<T> {
    type Item<'q> = Mut<'q, T>;
    const COLUMNS: usize = 1;
    const CHECK: () = assert!(T::WRITABLE, "this engine component is read only in a query");
    fn terms(out: &mut Vec<TermDecl>) {
        const { assert!(T::WRITABLE, "this engine component is read only in a query") };
        out.push((T::TERM, ACKEE_TERM_WRITE_MARKED));
    }
    unsafe fn fetch<'q>(chunk: &Run, column: usize, row: usize) -> Mut<'q, T> {
        Mut {
            // SAFETY: caller contract.
            value: unsafe { &mut *chunk.column::<T>(column).add(row) },
            run: *chunk,
            column: column as u32,
            row: row as u32,
            marked: false,
        }
    }
}

macro_rules! tuple_query_data {
    ($($name:ident),*) => {
        // SAFETY: each element's terms and columns, in order.
        unsafe impl<$($name: QueryData),*> QueryData for ($($name,)*) {
            type Item<'q> = ($($name::Item<'q>,)*);
            const COLUMNS: usize = 0 $(+ $name::COLUMNS)*;
            const CHECK: () = { $(let () = $name::CHECK;)* };
            fn terms(out: &mut Vec<TermDecl>) {
                $($name::terms(out);)*
            }
            #[allow(unused_assignments, non_snake_case)]
            unsafe fn fetch<'q>(chunk: &Run, column: usize, row: usize) -> Self::Item<'q> {
                let mut at = column;
                $(
                    // SAFETY: caller contract, element by element.
                    let $name = unsafe { $name::fetch(chunk, at, row) };
                    at += $name::COLUMNS;
                )*
                ($($name,)*)
            }
        }
    };
}
tuple_query_data!(A);
tuple_query_data!(A, B);
tuple_query_data!(A, B, C);
tuple_query_data!(A, B, C, D);
tuple_query_data!(A, B, C, D, E);
tuple_query_data!(A, B, C, D, E, F);
tuple_query_data!(A, B, C, D, E, F, G);
tuple_query_data!(A, B, C, D, E, F, G, H);

/// Narrows a query without fetching: [`With`], [`Without`], [`Added`], [`Changed`], or a tuple.
pub trait QueryFilter {
    fn terms(out: &mut Vec<TermDecl>);
}

impl QueryFilter for () {
    fn terms(_: &mut Vec<TermDecl>) {}
}

/// Only entities that have `T`.
pub struct With<T>(PhantomData<T>);
/// Only entities that do not have `T`.
pub struct Without<T>(PhantomData<T>);
/// Only rows whose `T` was added since the system last ran.
pub struct Added<T>(PhantomData<T>);
/// Only rows whose `T` was added or changed since the system last ran.
pub struct Changed<T>(PhantomData<T>);

macro_rules! filters {
    ($($filter:ident => $access:ident),*) => {$(
        impl<T: Term> QueryFilter for $filter<T> {
            fn terms(out: &mut Vec<TermDecl>) {
                out.push((T::TERM, $access));
            }
        }
    )*};
}
filters!(With => ACKEE_TERM_WITH, Without => ACKEE_TERM_WITHOUT, Added => ACKEE_TERM_ADDED, Changed => ACKEE_TERM_CHANGED);

macro_rules! tuple_filter {
    ($($name:ident),*) => {
        impl<$($name: QueryFilter),*> QueryFilter for ($($name,)*) {
            fn terms(out: &mut Vec<TermDecl>) {
                $($name::terms(out);)*
            }
        }
    };
}
tuple_filter!(A);
tuple_filter!(A, B);
tuple_filter!(A, B, C);
tuple_filter!(A, B, C, D);

/// What a system's run is handed: its time, its piece, and the engine.
pub struct SystemCtx {
    raw: AckeeSystemContext,
    engine: AckeeContext,
}

impl SystemCtx {
    /// # Safety
    /// `raw` must be the context the engine passed to the running system.
    #[doc(hidden)]
    pub unsafe fn from_raw(raw: &AckeeSystemContext) -> Self {
        Self {
            raw: *raw,
            engine: AckeeContext {
                api: raw.api,
                host: raw.host,
                entity: AckeeEntity::default(),
            },
        }
    }

    /// The frame's time in seconds, or the fixed step's in a fixed-update system.
    pub fn delta_seconds(&self) -> f32 {
        self.raw.delta_seconds
    }

    /// A parallel system's piece of its first query, and how many pieces there are; `(0, 1)`
    /// for any other system.
    pub fn piece(&self) -> (u32, u32) {
        (self.raw.piece, self.raw.piece_count)
    }

    /// The rest of the engine's API. A main-thread system has all of it; any other system has
    /// what a parallel tick has, and no call that names an entity (they return their defaults).
    pub fn engine(&self) -> Context<'_> {
        // SAFETY: the context's host is the running system's.
        unsafe { Context::from_raw(&self.engine) }
    }

    pub(crate) fn host(&self) -> *mut c_void {
        self.raw.host
    }
}

/// What a query holds of its type parameters: nothing, covariantly, and `Send` whatever they are.
type QueryMarker<D, F> = PhantomData<(fn() -> D, fn() -> F)>;
/// What a walk over a query holds: the query's mutable borrow, and its data type.
type RowsMarker<'q, D> = PhantomData<(&'q mut (), fn() -> D)>;

/// A system's query: entities with `D`'s components that pass `F`'s filters.
pub struct Query<D: QueryData, F: QueryFilter = ()> {
    host: *mut c_void,
    index: u32,
    _marker: QueryMarker<D, F>,
}

impl<D: QueryData, F: QueryFilter> Query<D, F> {
    #[doc(hidden)]
    pub fn new(ctx: &SystemCtx, index: u32) -> Self {
        Self {
            host: ctx.host(),
            index,
            _marker: PhantomData,
        }
    }

    /// Every row, in the engine's order.
    pub fn iter(&mut self) -> QueryIter<'_, D> {
        QueryIter {
            host: self.host,
            index: self.index,
            run: None,
            row: 0,
            _marker: PhantomData,
        }
    }

    /// Calls `f` for every row.
    pub fn for_each(&mut self, mut f: impl FnMut(D::Item<'_>)) {
        for item in self.iter() {
            f(item);
        }
    }

    /// Every run of rows, with its entities and offset, for walking a run as a whole.
    pub fn runs(&mut self) -> Runs<'_, D> {
        Runs {
            host: self.host,
            index: self.index,
            _marker: PhantomData,
        }
    }
}

impl<'q, D: QueryData, F: QueryFilter> IntoIterator for &'q mut Query<D, F> {
    type Item = D::Item<'q>;
    type IntoIter = QueryIter<'q, D>;
    fn into_iter(self) -> QueryIter<'q, D> {
        self.iter()
    }
}

fn next_run(host: *mut c_void, index: u32) -> Option<Run> {
    let api = crate::context::api_table()?;
    if api.abi_minor < ACKEE_DATA_SYSTEMS_MINOR {
        return None;
    }
    // SAFETY: a zeroed chunk is a valid "nothing yet".
    let mut raw: AckeeChunk = unsafe { std::mem::zeroed() };
    // SAFETY: the running system's host pointer and a writable chunk.
    unsafe { (api.system_query_next)(host, index, &mut raw) }.then_some(Run {
        raw,
        host,
        query: index,
    })
}

/// The rows of a [`Query`].
pub struct QueryIter<'q, D: QueryData> {
    host: *mut c_void,
    index: u32,
    run: Option<Run>,
    row: usize,
    _marker: RowsMarker<'q, D>,
}

impl<'q, D: QueryData> Iterator for QueryIter<'q, D> {
    type Item = D::Item<'q>;

    fn next(&mut self) -> Option<D::Item<'q>> {
        loop {
            if let Some(run) = &self.run
                && self.row < run.len()
            {
                let row = self.row;
                self.row += 1;
                // SAFETY: a run of this query; each row is handed out once.
                return Some(unsafe { D::fetch(run, 0, row) });
            }
            self.run = Some(next_run(self.host, self.index)?);
            self.row = 0;
        }
    }
}

/// The runs of a [`Query`].
pub struct Runs<'q, D: QueryData> {
    host: *mut c_void,
    index: u32,
    _marker: RowsMarker<'q, D>,
}

impl<'q, D: QueryData> Iterator for Runs<'q, D> {
    type Item = RunOf<'q, D>;
    fn next(&mut self) -> Option<RunOf<'q, D>> {
        Some(RunOf {
            run: next_run(self.host, self.index)?,
            _marker: PhantomData,
        })
    }
}

/// One run of a [`Query`]'s rows.
pub struct RunOf<'q, D: QueryData> {
    run: Run,
    _marker: RowsMarker<'q, D>,
}

impl<'q, D: QueryData> RunOf<'q, D> {
    pub fn len(&self) -> usize {
        self.run.len()
    }

    pub fn is_empty(&self) -> bool {
        self.run.is_empty()
    }

    pub fn entities(&self) -> &[Entity] {
        self.run.entities()
    }

    /// Where the run's first row sits in the whole walk.
    pub fn offset(&self) -> u64 {
        self.run.offset()
    }

    /// The run's rows.
    pub fn rows(&mut self) -> impl Iterator<Item = D::Item<'_>> {
        let run = self.run;
        // SAFETY: a run of this query; each row is handed out once per call of `rows`, which
        // borrows the run mutably.
        (0..run.len()).map(move |row| unsafe { D::fetch(&run, 0, row) })
    }
}

/// Read access to a module resource from a system. A resource the engine holds no value for
/// reads as its default.
pub struct Res<R: Resource> {
    value: *const R,
    fallback: R,
}

impl<R: Resource> Res<R> {
    #[doc(hidden)]
    pub fn new(ctx: &SystemCtx, index: u32) -> Self {
        Self {
            value: system_resource(ctx, index).cast(),
            fallback: R::default(),
        }
    }
}

impl<R: Resource> Deref for Res<R> {
    type Target = R;
    fn deref(&self) -> &R {
        if self.value.is_null() {
            return &self.fallback;
        }
        // SAFETY: the engine's value of the declared resource, valid for the run.
        unsafe { &*self.value }
    }
}

/// Write access to a module resource from a system.
pub struct ResMut<R: Resource> {
    value: *mut R,
    fallback: R,
}

impl<R: Resource> ResMut<R> {
    #[doc(hidden)]
    pub fn new(ctx: &SystemCtx, index: u32) -> Self {
        Self {
            value: system_resource(ctx, index).cast(),
            fallback: R::default(),
        }
    }
}

impl<R: Resource> Deref for ResMut<R> {
    type Target = R;
    fn deref(&self) -> &R {
        if self.value.is_null() {
            return &self.fallback;
        }
        // SAFETY: the engine's value of the declared resource, valid for the run.
        unsafe { &*self.value }
    }
}

impl<R: Resource> DerefMut for ResMut<R> {
    fn deref_mut(&mut self) -> &mut R {
        if self.value.is_null() {
            return &mut self.fallback;
        }
        // SAFETY: as above; the system declared the write, so it has the value alone.
        unsafe { &mut *self.value }
    }
}

fn system_resource(ctx: &SystemCtx, index: u32) -> *mut c_void {
    match crate::context::api_table() {
        // SAFETY: the running system's host pointer.
        Some(api) if api.abi_minor >= ACKEE_DATA_SYSTEMS_MINOR => unsafe {
            (api.system_resource)(ctx.host(), index)
        },
        _ => std::ptr::null_mut(),
    }
}

/// Values a command can carry: data components and the engine's [`Transform`].
///
/// # Safety
/// `Self` must be laid out as the component `TERM` names.
pub unsafe trait Spawnable: Term {}
// SAFETY: a data component's own layout.
unsafe impl<T: Data> Spawnable for T {}
// SAFETY: asserted above.
unsafe impl Spawnable for Transform {}

/// Several values spawned together: a [`Spawnable`] or a tuple of them.
pub trait Bundle {
    fn for_each(&self, f: &mut dyn FnMut(&'static str, *const c_void));
}

impl<T: Spawnable> Bundle for T {
    fn for_each(&self, f: &mut dyn FnMut(&'static str, *const c_void)) {
        f(T::TERM, std::ptr::from_ref(self).cast());
    }
}

macro_rules! tuple_bundle {
    ($($name:ident),*) => {
        impl<$($name: Spawnable),*> Bundle for ($($name,)*) {
            #[allow(non_snake_case)]
            fn for_each(&self, f: &mut dyn FnMut(&'static str, *const c_void)) {
                let ($($name,)*) = self;
                $(f($name::TERM, std::ptr::from_ref($name).cast());)*
            }
        }
    };
}
tuple_bundle!(A);
tuple_bundle!(A, B);
tuple_bundle!(A, B, C);
tuple_bundle!(A, B, C, D);
tuple_bundle!(A, B, C, D, E);
tuple_bundle!(A, B, C, D, E, F);
tuple_bundle!(A, B, C, D, E, F, G);
tuple_bundle!(A, B, C, D, E, F, G, H);

/// Handles by name, looked up once per name for as long as their holder lives.
#[derive(Default)]
struct Handles(Vec<(&'static str, u32)>);

impl Handles {
    fn get(&mut self, api: &AckeeApi, host: *mut c_void, name: &'static str) -> u32 {
        if let Some((_, handle)) = self
            .0
            .iter()
            .find(|(n, _)| std::ptr::eq(*n, name) || *n == name)
        {
            return *handle;
        }
        let text = AckeeStr {
            data: name.as_ptr().cast(),
            length: name.len(),
        };
        // SAFETY: the host pointer of the running callback or system; the name is valid.
        let handle = unsafe { (api.data_handle)(host, text) };
        if handle != 0 {
            self.0.push((name, handle));
        }
        handle
    }
}

/// Structural changes queued by a system (declared with `ACKEE_SYSTEM_COMMANDS`, which a
/// `Commands` parameter does), applied in the stage's serial order once the system's layer has
/// finished: so the ids spawned entities get never depend on which thread finished first.
pub struct Commands {
    host: *mut c_void,
    handles: Handles,
}

impl Commands {
    #[doc(hidden)]
    pub fn new(ctx: &SystemCtx) -> Self {
        Self {
            host: ctx.host(),
            handles: Handles::default(),
        }
    }

    pub(crate) fn for_host(host: *mut c_void) -> Self {
        Self {
            host,
            handles: Handles::default(),
        }
    }

    fn api(&self) -> Option<&'static AckeeApi> {
        crate::context::api_table().filter(|api| api.abi_minor >= ACKEE_DATA_SYSTEMS_MINOR)
    }

    /// Runs `f` with the engine's API as a callback has it, over this queue's host.
    pub(crate) fn with_context<R>(&self, f: impl FnOnce(&mut Context<'_>) -> R) -> Option<R> {
        let raw = AckeeContext {
            api: self.api()?,
            host: self.host,
            entity: AckeeEntity::default(),
        };
        Some(f(&mut Context { raw: &raw }))
    }

    /// Queues spawning an entity with `bundle`'s components. The returned entity is a
    /// placeholder until the queue is applied: this queue's later commands, and entity fields
    /// of the values it queues, may name it.
    pub fn spawn(&mut self, bundle: impl Bundle) -> Entity {
        let Some(api) = self.api() else {
            return Entity::default();
        };
        let mut handles = Vec::new();
        let mut values = Vec::new();
        let host = self.host;
        let cache = &mut self.handles;
        bundle.for_each(&mut |name, value| {
            handles.push(cache.get(api, host, name));
            values.push(value);
        });
        // SAFETY: `count` handles and values, each valid for its component's size.
        Entity(unsafe {
            (api.command_spawn)(
                host,
                handles.as_ptr(),
                values.as_ptr(),
                handles.len() as u32,
            )
        })
    }

    /// Queues inserting (or replacing) `value` on `entity`.
    pub fn insert<T: Spawnable>(&mut self, entity: Entity, value: T) -> bool {
        let Some(api) = self.api() else {
            return false;
        };
        let handle = self.handles.get(api, self.host, T::TERM);
        // SAFETY: the value is valid for its component's size.
        unsafe {
            (api.command_insert)(
                self.host,
                entity.0,
                handle,
                std::ptr::from_ref(&value).cast(),
            )
        }
    }

    /// Queues removing the data component `T` from `entity`.
    pub fn remove<T: Data>(&mut self, entity: Entity) -> bool {
        let Some(api) = self.api() else {
            return false;
        };
        let handle = self.handles.get(api, self.host, <T as Term>::TERM);
        // SAFETY: the host pointer of the running callback or system.
        unsafe { (api.command_remove)(self.host, entity.0, handle) }
    }

    /// Queues despawning `entity` and its children, ending its behaviours' play.
    pub fn despawn(&mut self, entity: Entity) -> bool {
        let Some(api) = self.api() else {
            return false;
        };
        // SAFETY: as above.
        unsafe { (api.command_despawn)(self.host, entity.0) }
    }
}

// ----- Behaviours' typed access ------------------------------------------------------------

impl Context<'_> {
    /// Whether the engine has data components and systems (ABI 1.52).
    pub fn has_data_systems(&self) -> bool {
        self.api().abi_minor >= ACKEE_DATA_SYSTEMS_MINOR
    }

    fn data_ptr<T: Term>(&self, entity: Entity, write: bool) -> *mut T {
        if !self.has_data_systems() {
            return std::ptr::null_mut();
        }
        let text = AckeeStr {
            data: T::TERM.as_ptr().cast(),
            length: T::TERM.len(),
        };
        // SAFETY: the callback's host pointer and valid arguments.
        unsafe {
            let handle = (self.api().data_handle)(self.raw.host, text);
            (self.api().data_get)(self.raw.host, entity.0, handle, write).cast()
        }
    }

    /// `entity`'s data component `T` (or its `Transform`), valid until the callback returns or
    /// it next changes the world's shape. In a parallel tick, only the callback's own entity.
    pub fn get<T: Term>(&self, entity: Entity) -> Option<&T> {
        // SAFETY: the engine's value, valid for the callback.
        unsafe { self.data_ptr::<T>(entity, false).as_ref() }
    }

    /// [`Context::get`] for writing: stamps the component changed, which the next system's
    /// `Changed<T>` sees.
    pub fn get_mut<T: Term>(&mut self, entity: Entity) -> Option<&mut T> {
        const { assert!(T::WRITABLE, "this engine component is read only") };
        // SAFETY: as above; the callback holds the value alone for the call.
        unsafe { self.data_ptr::<T>(entity, true).as_mut() }
    }

    /// Queues inserting a data component on `entity`, applied at the end of the update as
    /// despawns are.
    pub fn insert<T: Spawnable>(&mut self, entity: Entity, value: T) -> bool {
        Commands::for_host(self.raw.host).insert(entity, value)
    }

    /// Queues removing a data component from `entity`, applied at the end of the update.
    pub fn remove<T: Data>(&mut self, entity: Entity) -> bool {
        Commands::for_host(self.raw.host).remove::<T>(entity)
    }

    /// Queues spawning an entity with data components, applied at the end of the update.
    pub fn spawn_data(&mut self, bundle: impl Bundle) -> Entity {
        Commands::for_host(self.raw.host).spawn(bundle)
    }

    fn resource_ptr<R: Resource>(&self, write: bool) -> *mut R {
        if !self.has_data_systems() {
            return std::ptr::null_mut();
        }
        let name = c_name(R::NAME);
        let text = AckeeStr {
            data: name.as_ptr().cast(),
            length: name.len(),
        };
        // SAFETY: the callback's host pointer and valid arguments.
        unsafe {
            let handle = (self.api().resource_handle)(self.raw.host, text);
            (self.api().resource_get)(self.raw.host, handle, write).cast()
        }
    }

    /// A module resource, valid until the callback returns. Refused in a parallel tick.
    pub fn resource<R: Resource>(&self) -> Option<&R> {
        // SAFETY: the engine's value, valid for the callback.
        unsafe { self.resource_ptr::<R>(false).as_ref() }
    }

    /// A module resource for writing. Refused in a parallel tick.
    pub fn resource_mut<R: Resource>(&mut self) -> Option<&mut R> {
        // SAFETY: as above; a callback runs alone.
        unsafe { self.resource_ptr::<R>(true).as_mut() }
    }
}

// ----- Declarations ------------------------------------------------------------------------

/// A system's declaration, as `#[system]` builds it from the function's signature.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct SystemDecl {
    pub name: &'static CStr,
    pub stage: u32,
    pub flags: u32,
    pub before: Vec<&'static str>,
    pub after: Vec<&'static str>,
    /// The engine system it runs in place of (ABI 1.56).
    pub replaces: Option<&'static str>,
    /// What makes it run (ABI 1.58): an `ACKEE_TRIGGER_*` constant and its subject.
    pub trigger: (u32, &'static str),
    pub queries: Vec<Vec<TermDecl>>,
    pub resources: Vec<(&'static str, bool)>,
    pub run: Option<unsafe extern "C" fn(*const AckeeSystemContext) -> AckeeStatus>,
}

impl SystemDecl {
    pub fn new(name: &'static CStr, stage: u32, flags: u32) -> Self {
        Self {
            name,
            stage,
            flags,
            before: Vec::new(),
            after: Vec::new(),
            replaces: None,
            trigger: (ACKEE_TRIGGER_EVERY_RUN, ""),
            queries: Vec::new(),
            resources: Vec::new(),
            run: None,
        }
    }

    pub fn before(mut self, label: &'static str) -> Self {
        self.before.push(label);
        self
    }

    pub fn after(mut self, label: &'static str) -> Self {
        self.after.push(label);
        self
    }

    pub fn replaces(mut self, label: &'static str) -> Self {
        self.replaces = Some(label);
        self
    }

    pub fn trigger(mut self, kind: u32, subject: &'static str) -> Self {
        self.trigger = (kind, subject);
        self
    }

    pub fn query<D: QueryData, F: QueryFilter>(mut self) -> Self {
        let mut terms = Vec::new();
        D::terms(&mut terms);
        F::terms(&mut terms);
        self.queries.push(terms);
        self
    }

    pub fn resource<R: Resource>(mut self, write: bool) -> Self {
        self.resources.push((c_name(R::NAME), write));
        self
    }

    pub fn commands(mut self) -> Self {
        self.flags |= ACKEE_SYSTEM_COMMANDS;
        self
    }

    pub fn run(
        mut self,
        run: unsafe extern "C" fn(*const AckeeSystemContext) -> AckeeStatus,
    ) -> Self {
        self.run = Some(run);
        self
    }
}

/// A system made by `#[system]`: a type named as the function is, in the type namespace, so
/// `ackee::module!`'s `systems:` list can name it.
pub trait System {
    fn declaration() -> SystemDecl;
}

/// Runs a system's body, catching a panic at the boundary.
///
/// # Safety
/// `raw` must be null or the context the engine passed to the system's `run`, valid for the
/// call.
#[doc(hidden)]
pub unsafe fn run_system(
    raw: *const AckeeSystemContext,
    name: &'static CStr,
    body: impl FnOnce(&SystemCtx),
) -> AckeeStatus {
    if raw.is_null() {
        return ACKEE_ERROR;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: not null, and valid for the call (the caller's contract).
        let ctx = unsafe { SystemCtx::from_raw(&*raw) };
        body(&ctx);
    }));
    match result {
        Ok(()) => ACKEE_OK,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string panic payload".into());
            crate::log(
                crate::LogLevel::Error,
                &format!(
                    "system {} panicked: {message}",
                    name.to_str().unwrap_or("?")
                ),
            );
            ACKEE_ERROR
        }
    }
}

/// Everything a module's data components, resources and systems put in its description, owned
/// for as long as the module is loaded.
#[doc(hidden)]
#[derive(Debug, Default)]
pub struct DataTables {
    pub(crate) data: Vec<AckeeDataInfo>,
    pub(crate) resources: Vec<AckeeDataInfo>,
    pub(crate) systems: Vec<AckeeSystemInfo>,
    /// What the infos point into.
    defaults: Vec<Box<[u128]>>,
    strings: Vec<Box<[AckeeStr]>>,
    terms: Vec<Box<[AckeeTermInfo]>>,
    queries: Vec<Box<[AckeeQueryInfo]>>,
    accesses: Vec<Box<[AckeeResourceAccess]>>,
}

fn str_of(text: &'static str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

/// One data component or resource's entry: its layout, fields and default value.
#[doc(hidden)]
pub struct DataEntry {
    name: &'static CStr,
    size: usize,
    align: usize,
    fields: &'static [FieldInfo],
    exts: &'static [FieldExt],
    defaults: Box<[u128]>,
    flags: u32,
    register: fn(&mut TypeRegistry),
}

fn default_bytes<T: Copy + Default>() -> Box<[u128]> {
    let value = T::default();
    let mut words = vec![0u128; size_of::<T>().div_ceil(16).max(1)].into_boxed_slice();
    // SAFETY: the words hold at least `size_of::<T>()` bytes; `T` is plain data.
    unsafe {
        std::ptr::copy_nonoverlapping(
            std::ptr::from_ref(&value).cast::<u8>(),
            words.as_mut_ptr().cast::<u8>(),
            size_of::<T>(),
        );
    }
    words
}

#[doc(hidden)]
pub fn data_entry<T: Data>() -> DataEntry {
    assert_eq!(T::FIELD_EXTS.len(), T::FIELDS.len());
    DataEntry {
        name: T::NAME,
        size: size_of::<T>(),
        align: align_of::<T>(),
        fields: T::FIELDS,
        exts: T::FIELD_EXTS,
        defaults: default_bytes::<T>(),
        flags: 0,
        register: T::register_types,
    }
}

#[doc(hidden)]
pub fn resource_entry<R: Resource>() -> DataEntry {
    assert_eq!(R::FIELD_EXTS.len(), R::FIELDS.len());
    DataEntry {
        name: R::NAME,
        size: size_of::<R>(),
        align: align_of::<R>(),
        fields: R::FIELDS,
        exts: R::FIELD_EXTS,
        defaults: default_bytes::<R>(),
        flags: if R::REPLICATED {
            ACKEE_DATA_REPLICATED
        } else {
            0
        } | if R::PERSISTENT {
            ACKEE_DATA_PERSISTENT
        } else {
            0
        },
        register: R::register_types,
    }
}

impl DataTables {
    fn info(&mut self, entry: DataEntry, types: &mut TypeRegistry) -> AckeeDataInfo {
        (entry.register)(types);
        let defaults = entry.defaults;
        let info = AckeeDataInfo {
            name: entry.name.as_ptr(),
            size: entry.size as u64,
            align: entry.align as u64,
            fields: entry.fields.as_ptr().cast(),
            field_count: entry.fields.len() as u32,
            field_ext_size: size_of::<AckeeFieldExt>() as u32,
            field_ext: entry.exts.as_ptr().cast(),
            defaults: defaults.as_ptr().cast(),
            flags: entry.flags,
            _reserved: 0,
        };
        self.defaults.push(defaults);
        info
    }

    #[doc(hidden)]
    pub fn new(
        data: Vec<DataEntry>,
        resources: Vec<DataEntry>,
        systems: Vec<SystemDecl>,
        types: &mut TypeRegistry,
    ) -> Self {
        let mut out = Self::default();
        let mut infos = Vec::with_capacity(data.len());
        for entry in data {
            infos.push(out.info(entry, types));
        }
        out.data = infos;
        let mut infos = Vec::with_capacity(resources.len());
        for entry in resources {
            infos.push(out.info(entry, types));
        }
        out.resources = infos;
        for system in systems {
            let before: Box<[AckeeStr]> = system.before.iter().copied().map(str_of).collect();
            let after: Box<[AckeeStr]> = system.after.iter().copied().map(str_of).collect();
            let mut queries = Vec::with_capacity(system.queries.len());
            for query in &system.queries {
                let terms: Box<[AckeeTermInfo]> = query
                    .iter()
                    .map(|&(name, access)| AckeeTermInfo {
                        component: str_of(name),
                        access,
                        _reserved: 0,
                    })
                    .collect();
                queries.push(AckeeQueryInfo {
                    terms: terms.as_ptr(),
                    term_count: terms.len() as u32,
                    term_size: size_of::<AckeeTermInfo>() as u32,
                });
                out.terms.push(terms);
            }
            let queries: Box<[AckeeQueryInfo]> = queries.into_boxed_slice();
            let accesses: Box<[AckeeResourceAccess]> = system
                .resources
                .iter()
                .map(|&(name, write)| AckeeResourceAccess {
                    resource: str_of(name),
                    write: u32::from(write),
                    _reserved: 0,
                })
                .collect();
            out.systems.push(AckeeSystemInfo {
                name: system.name.as_ptr(),
                stage: system.stage,
                flags: system.flags,
                before: before.as_ptr(),
                before_count: before.len() as u32,
                after_count: after.len() as u32,
                after: after.as_ptr(),
                queries: queries.as_ptr(),
                query_count: queries.len() as u32,
                query_size: size_of::<AckeeQueryInfo>() as u32,
                resources: accesses.as_ptr(),
                resource_count: accesses.len() as u32,
                resource_size: size_of::<AckeeResourceAccess>() as u32,
                run: system.run,
                replaces: system.replaces.map_or(
                    AckeeStr {
                        data: std::ptr::null(),
                        length: 0,
                    },
                    str_of,
                ),
                trigger: system.trigger.0,
                _trigger_reserved: 0,
                trigger_subject: str_of(system.trigger.1),
            });
            out.strings.push(before);
            out.strings.push(after);
            out.queries.push(queries);
            out.accesses.push(accesses);
        }
        out
    }
}

macro_rules! opaque_debug {
    ($([$($generics:tt)*] $ty:ty),* $(,)?) => {$(
        impl<$($generics)*> std::fmt::Debug for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($ty)).finish_non_exhaustive()
            }
        }
    )*};
}

opaque_debug! {
    [] Run,
    [T] Marked<T>,
    [T] Mut<'_, T>,
    [T] With<T>,
    [T] Without<T>,
    [T] Added<T>,
    [T] Changed<T>,
    [] SystemCtx,
    [D: QueryData, F: QueryFilter] Query<D, F>,
    [D: QueryData] QueryIter<'_, D>,
    [D: QueryData] Runs<'_, D>,
    [D: QueryData] RunOf<'_, D>,
    [R: Resource] Res<R>,
    [R: Resource] ResMut<R>,
    [] Commands,
    [] Handles,
    [] DataEntry,
}
