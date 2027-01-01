//! Module systems (Phase 26): functions a module declares with queries over data and engine
//! components, which the schedule runs beside the engine's own systems.
//!
//! A system's declaration is all it can reach. The host turns its queries, its resources and
//! its commands into an [`Access`], and the schedule puts it in a layer beside anything that
//! provably touches none of the same things. Its `run` walks its queries with
//! `system_query_next`, one call across the boundary per run of rows, and the only columns it
//! is ever handed are its queries' own: there is no undeclared path to component data to catch.
//!
//! - A system without `ACKEE_SYSTEM_MAIN_THREAD` runs with a view of the world limited to its
//!   access, on whatever worker the layer gives it, and its engine calls are those a parallel
//!   tick may make (none that names an entity).
//! - A main-thread system runs alone, with the whole API. Its walks are cursors that look the
//!   world up afresh at every call, so it may spawn or insert between them.
//! - A parallel system (`ACKEE_SYSTEM_PARALLEL`) has its first query split into pieces of
//!   [`PIECE_ROWS`] rows, and `run` is called once per piece across the workers. The pieces are
//!   fixed by the rows, not by the thread count, and their commands are applied in piece order,
//!   so a run at `ACKEE_THREADS=1` makes the same world.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ackee_ecs::{
    Access, ComponentId, DynamicChunk, DynamicCursor, DynamicQuery, DynamicResourceId, EventKind,
    SystemWorld, Ticks, World,
};
use ackee_script_api::*;

use crate::ScriptHost;
use crate::api::{HOST_API, HostState};
use crate::module_commands::ModuleCommands;
use crate::types::{c_string, table};

/// Rows per piece of a parallel system's first query.
pub(crate) const PIECE_ROWS: usize = 1024;

pub(crate) type SystemRunFn = unsafe extern "C" fn(*const AckeeSystemContext) -> AckeeStatus;

/// A system as its module declared it.
#[derive(Debug, Clone)]
pub(crate) struct SystemDef {
    pub(crate) name: String,
    pub(crate) stage: u32,
    pub(crate) flags: u32,
    pub(crate) before: Vec<String>,
    pub(crate) after: Vec<String>,
    /// The engine system it runs in place of (ABI 1.56), as the module named it.
    pub(crate) replaces: Option<String>,
    /// Each query's terms: the component's name and the `ACKEE_TERM_*` access.
    pub(crate) queries: Vec<Vec<(String, u32)>>,
    /// Resources by name, and whether written.
    pub(crate) resources: Vec<(String, bool)>,
    pub(crate) run: SystemRunFn,
    /// What makes it run (ABI 1.58): an `ACKEE_TRIGGER_*` constant and its subject.
    pub(crate) trigger: (u32, String),
}

/// # Safety
/// `s` must be null-or-valid for its length.
unsafe fn abi_str(s: AckeeStr) -> Result<String, String> {
    if s.data.is_null() || s.length == 0 {
        return Err("an empty name".into());
    }
    // SAFETY: caller contract.
    let bytes = unsafe { std::slice::from_raw_parts(s.data.cast::<u8>(), s.length) };
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| "a name that is not UTF-8".into())
}

/// # Safety
/// `ptr` must be null or valid for `count` strings.
unsafe fn abi_strs(ptr: *const AckeeStr, count: u32) -> Result<Vec<String>, String> {
    // SAFETY: caller contract; `AckeeStr` has had one layout since it was added.
    let raw = unsafe { table(ptr, count, size_of::<AckeeStr>()) }?;
    raw.into_iter()
        // SAFETY: each string is valid for its length (caller contract).
        .map(|s| unsafe { abi_str(s) })
        .collect()
}

/// Reads a module's system table (ABI 1.52).
///
/// # Safety
/// The table and everything it points at must be valid as documented for [`AckeeSystemInfo`].
pub(crate) unsafe fn read_systems(
    infos: *const AckeeSystemInfo,
    count: u32,
    entry_size: u32,
) -> Result<Vec<SystemDef>, String> {
    // SAFETY: caller contract.
    let infos = unsafe { table(infos, count, entry_size as usize) }?;
    let mut out: Vec<SystemDef> = Vec::with_capacity(infos.len());
    for info in infos {
        // SAFETY: caller contract.
        let name = unsafe { c_string(info.name) }.ok_or("a system has no name")?;
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!(
                "system name `{name}` must use only letters, digits and `_`"
            ));
        }
        let fail = |e: String| format!("system `{name}`: {e}");
        if info.stage > ACKEE_STAGE_POST_UPDATE {
            return Err(fail(format!("unknown stage {}", info.stage)));
        }
        let run = info
            .run
            .ok_or_else(|| fail("it has no `run` function".into()))?;
        // SAFETY: caller contract.
        let before = unsafe { abi_strs(info.before, info.before_count) }.map_err(fail)?;
        // `replaces` (ABI 1.56) is read as a list of one string, or of none where it is null: a
        // module built before 1.56 declared a shorter entry, which `table` zero-fills.
        let replaces_count = u32::from(!info.replaces.data.is_null());
        // SAFETY: caller contract; `&info.replaces` is one valid `AckeeStr` when counted, and a
        // shorter entry (before 1.58) zero-fills the trigger's subject to an empty string.
        let (after, replaces, subject) = unsafe {
            (
                abi_strs(info.after, info.after_count),
                abi_strs(&info.replaces, replaces_count),
                abi_str(info.trigger_subject),
            )
        };
        let after = after.map_err(fail)?;
        let replaces = replaces
            .map_err(|e| fail(format!("what it replaces: {e}")))?
            .into_iter()
            .next();
        // The trigger (ABI 1.58), which a shorter entry zero-fills to "every run".
        let trigger = match info.trigger {
            ACKEE_TRIGGER_EVERY_RUN => (ACKEE_TRIGGER_EVERY_RUN, String::new()),
            kind @ ACKEE_TRIGGER_ON_EVENT..=ACKEE_TRIGGER_ON_REMOVED => {
                let subject = subject.map_err(|e| fail(format!("its trigger has {e}")))?;
                (kind, subject)
            }
            kind => return Err(fail(format!("unknown trigger {kind}"))),
        };
        // SAFETY: caller contract.
        let query_infos =
            unsafe { table(info.queries, info.query_count, info.query_size as usize) }
                .map_err(fail)?;
        let mut queries = Vec::with_capacity(query_infos.len());
        for (q, query) in query_infos.iter().enumerate() {
            // SAFETY: caller contract.
            let terms = unsafe { table(query.terms, query.term_count, query.term_size as usize) }
                .map_err(|e| fail(format!("query {q}: {e}")))?;
            let mut out_terms = Vec::with_capacity(terms.len());
            for term in terms {
                // SAFETY: caller contract.
                let component = unsafe { abi_str(term.component) }
                    .map_err(|e| fail(format!("query {q} has a term with {e}")))?;
                if term.access > ACKEE_TERM_WRITE_MARKED {
                    return Err(fail(format!(
                        "query {q}'s term `{component}` has unknown access {}",
                        term.access
                    )));
                }
                out_terms.push((component, term.access));
            }
            if out_terms.is_empty() {
                return Err(fail(format!("query {q} has no terms")));
            }
            queries.push(out_terms);
        }
        // SAFETY: caller contract.
        let resource_infos = unsafe {
            table(
                info.resources,
                info.resource_count,
                info.resource_size as usize,
            )
        }
        .map_err(fail)?;
        let mut resources = Vec::with_capacity(resource_infos.len());
        for resource in resource_infos {
            // SAFETY: caller contract.
            let named = unsafe { abi_str(resource.resource) }
                .map_err(|e| fail(format!("a resource with {e}")))?;
            resources.push((named, resource.write != 0));
        }
        if out.iter().any(|s| s.name == name) {
            return Err(format!("system `{name}` is declared twice"));
        }
        out.push(SystemDef {
            name,
            stage: info.stage,
            flags: info.flags,
            before,
            after,
            replaces,
            queries,
            resources,
            run,
            trigger,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The text of a term's access, for the editor and the schedule's description.
pub(crate) fn access_name(access: u32) -> &'static str {
    match access {
        ACKEE_TERM_READ => "read",
        ACKEE_TERM_WRITE => "write",
        ACKEE_TERM_WITH => "with",
        ACKEE_TERM_WITHOUT => "without",
        ACKEE_TERM_ADDED => "added",
        ACKEE_TERM_CHANGED => "changed",
        ACKEE_TERM_WRITE_MARKED => "write (marked)",
        _ => "?",
    }
}

/// A loaded system, resolved against the world: what the schedule is given.
pub(crate) struct ModuleSystem {
    /// `module.name`.
    pub(crate) label: String,
    pub(crate) module: usize,
    pub(crate) stage: usize,
    pub(crate) flags: u32,
    pub(crate) before: Vec<String>,
    pub(crate) after: Vec<String>,
    /// The engine system it runs in place of (ADR 0156).
    pub(crate) replaces: Option<String>,
    /// Where it goes when nothing orders it (after the stage's behaviours).
    pub(crate) default_after: Vec<String>,
    pub(crate) access: Access,
    /// What it touches, by name and access, for the schedule's description.
    pub(crate) names: Vec<String>,
    pub(crate) runtime: Arc<SystemRuntime>,
    /// Each query's terms as text, and the resources, for the editor.
    pub(crate) query_text: Vec<Vec<String>>,
    pub(crate) resource_text: Vec<String>,
    /// What makes it run, for the editor: empty for every run.
    pub(crate) trigger_text: String,
}

/// What makes a system run (ADR 0158).
pub(crate) enum Trigger {
    EveryRun,
    /// The event by name.
    Event(String),
    /// The component left an entity.
    Removed(ComponentId),
    /// The component was added or changed: a query of only that filter.
    Rows(Box<DynamicQuery>),
}

/// One thing that fired a system: what `system_event` gives it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Fired {
    /// Zeroed for an event of the whole world.
    pub(crate) entity: AckeeEntity,
    pub(crate) data: Vec<u8>,
}

/// A trigger and how far its system has looked.
pub(crate) struct TriggerState {
    trigger: Trigger,
    /// The event log's record it last saw.
    seen: u64,
    /// The change tick of its last run, from which its trigger and its queries' `Added` and
    /// `Changed` count: the schedule's own is of the last time the system was asked.
    ran: u64,
}

impl TriggerState {
    /// A trigger that sees events from `cursor` on, and every component there is as new.
    pub(crate) fn new(trigger: Trigger, cursor: u64) -> Self {
        Self {
            trigger,
            seen: cursor,
            ran: 0,
        }
    }

    /// Takes another's trigger, going on from where this one has looked: the same rule, checked
    /// again after a module changed.
    pub(crate) fn become_like(&mut self, other: Self) {
        self.trigger = other.trigger;
    }

    /// [`TriggerState::poll`] for a system that runs alone: its ticks are the world's own.
    pub(crate) fn poll_alone(&mut self, world: &mut World) -> Option<(Vec<Fired>, Ticks)> {
        let ticks = Ticks {
            last_run: world.last_change_tick(),
            this_run: world.change_tick(),
        };
        // SAFETY: the world is borrowed mutably, so nothing else writes the trigger's component.
        unsafe { self.poll(world, ticks) }
    }

    /// What fired since the last run; `Some(None)` if there is no trigger, `None` if nothing did.
    pub(crate) fn poll_exclusive(&mut self, world: &mut World) -> Option<Option<Vec<Fired>>> {
        let (fired, _) = self.poll_alone(world)?;
        Some((!matches!(self.trigger, Trigger::EveryRun)).then_some(fired))
    }

    /// What fired since the last run, and the ticks to run with; `None` if nothing did.
    ///
    /// # Safety
    /// Nothing may write the trigger's component meanwhile: it is in the system's access.
    unsafe fn poll(&mut self, world: &World, ticks: Ticks) -> Option<(Vec<Fired>, Ticks)> {
        let window = Ticks {
            last_run: self.ran,
            this_run: ticks.this_run,
        };
        let logged = |kind: &EventKind, seen: u64| -> Vec<Fired> {
            world
                .events_since(seen)
                .filter(|r| r.kind == *kind)
                .map(|r| Fired {
                    entity: r.entity.map(crate::to_abi_entity).unwrap_or_default(),
                    data: r.data.clone(),
                })
                .collect()
        };
        let fired = match &mut self.trigger {
            Trigger::EveryRun => return Some((Vec::new(), ticks)),
            Trigger::Event(name) => logged(&EventKind::Event(name.clone()), self.seen),
            Trigger::Removed(component) => logged(&EventKind::Removed(*component), self.seen),
            Trigger::Rows(query) => {
                query.refresh_for(world);
                // SAFETY: the query only filters, and nothing writes its component (caller).
                unsafe { world.query_dynamic_unchecked(query, window) }
                    .entities()
                    .into_iter()
                    .map(|e| Fired {
                        entity: crate::to_abi_entity(e),
                        data: Vec::new(),
                    })
                    .collect()
            }
        };
        self.seen = world.event_cursor();
        if fired.is_empty() {
            return None;
        }
        self.ran = ticks.this_run;
        Some((fired, window))
    }
}

/// What a system's body holds: its code, its queries and what it ran like.
pub(crate) struct SystemRuntime {
    pub(crate) label: String,
    run: SystemRunFn,
    pub(crate) flags: u32,
    stage: u32,
    queries: Mutex<Vec<DynamicQuery>>,
    trigger: Mutex<TriggerState>,
    resources: Vec<(DynamicResourceId, bool)>,
    /// Cleared before the module's code goes (a reload or an unload), so a schedule that still
    /// holds the body for the rest of a stage does not call into an unloaded library.
    pub(crate) alive: AtomicBool,
    abi_minor: u32,
    /// The last run's time in nanoseconds, for the editor's systems list.
    pub(crate) last_nanos: AtomicU64,
    /// Rows the last run was handed.
    pub(crate) last_rows: AtomicU64,
    warned: AtomicBool,
}

/// A stage's time step in seconds.
pub(crate) fn stage_delta(world: &World, stage: u32) -> f32 {
    if stage == ACKEE_STAGE_FIXED_UPDATE {
        world
            .resource::<ackee_core::FixedTime>()
            .map_or(0.0, ackee_core::FixedTime::step_secs)
    } else {
        world
            .resource::<ackee_core::Time>()
            .map_or(0.0, ackee_core::Time::delta_secs)
    }
}

/// What `system_query_next` and its siblings work on for the call that is running.
pub(crate) struct SystemRun<'w> {
    /// Looked at afresh by each call: a main-thread system changes the world between them.
    world: *const World,
    ticks: Ticks,
    /// The time step it runs with.
    pub(crate) delta: f32,
    walks: Vec<Walk<'w>>,
    resources: Vec<Option<NonNull<u8>>>,
    pub(crate) commands: bool,
    columns: Vec<*mut u8>,
    rows: u64,
    /// What fired the system (ABI 1.58); empty for one that runs every time.
    pub(crate) events: &'w [Fired],
    /// A client's re-simulation: only these entities' rows are handed out (one at a time).
    only: Option<*const std::collections::HashSet<ackee_ecs::Entity>>,
}

enum Walk<'w> {
    /// A walk that cannot change the world's shape: chunks borrowed from it.
    Chunks {
        query: &'w DynamicQuery,
        /// For a parallel system's first query: the piece.
        piece: Option<usize>,
        chunks: Vec<DynamicChunk<'w>>,
        at: usize,
        started: bool,
    },
    /// A main-thread walk: a cursor, the world and the query's archetype cache looked up
    /// afresh at every call.
    Cursor {
        query: *mut DynamicQuery,
        cursor: DynamicCursor,
    },
}

impl<'w> SystemRun<'w> {
    /// What a data rule's function runs with (ADR 0159): no queries, only what fired the rule.
    pub(crate) fn for_rule(world: &World, delta: f32, events: &'w [Fired]) -> Self {
        Self {
            world,
            ticks: Ticks {
                last_run: world.last_change_tick(),
                this_run: world.change_tick(),
            },
            delta,
            walks: Vec::new(),
            resources: Vec::new(),
            commands: true,
            columns: Vec::new(),
            rows: 0,
            events,
            only: None,
        }
    }

    /// The next run of query `index` into `out`.
    pub(crate) fn next(&mut self, index: usize, out: &mut AckeeChunk) -> bool {
        // SAFETY: the world outlives the run; nothing mutates it while this call runs.
        let (world, ticks) = (unsafe { &*self.world }, self.ticks);
        *out = AckeeChunk {
            entities: std::ptr::null(),
            count: 0,
            column_count: 0,
            columns: std::ptr::null(),
            offset: 0,
        };
        let Some(walk) = self.walks.get_mut(index) else {
            return false;
        };
        let run = match walk {
            Walk::Chunks {
                query,
                piece,
                chunks,
                at,
                started,
            } => {
                if !*started {
                    // SAFETY: the walk's queries are the system's declared access, which the
                    // layer's construction gives it alone; a parallel system's pieces each
                    // take one chunk of the first query, so no two hand out the same rows.
                    let iter = unsafe { world.query_dynamic_unchecked(query, ticks) };
                    *chunks = match piece {
                        Some(piece) => iter
                            .split(PIECE_ROWS)
                            .into_iter()
                            .nth(*piece)
                            .into_iter()
                            .collect(),
                        None => iter.chunks(),
                    };
                    *at = 0;
                    *started = true;
                }
                loop {
                    let Some(chunk) = chunks.get_mut(*at) else {
                        // Done: the next call starts again.
                        *started = false;
                        break None;
                    };
                    if let Some(run) = chunk.next_run(usize::MAX, &mut self.columns) {
                        break Some(run);
                    }
                    *at += 1;
                }
            }
            Walk::Cursor { query, cursor } => {
                // SAFETY: the system's own query, reached only here and in `mark_changed`; the
                // system may have made archetypes since the last call.
                let query = unsafe { &mut **query };
                query.refresh_for(world);
                let query: &DynamicQuery = query;
                // SAFETY: the set outlives the run (the caller's).
                let only = self.only.map(|only| unsafe { &*only });
                let run = loop {
                    // SAFETY: a main-thread system runs alone; the cursor looks the world up
                    // afresh. A re-simulation takes one row at a time and skips the rows of
                    // entities it does not predict.
                    let run = unsafe {
                        world.query_dynamic_next_run(
                            query,
                            ticks,
                            cursor,
                            if only.is_some() { 1 } else { usize::MAX },
                            &mut self.columns,
                        )
                    };
                    match (run, only) {
                        (Some(run), Some(only)) if !only.contains(&run.entities[0]) => continue,
                        (run, _) => break run,
                    }
                };
                if run.is_none() {
                    *cursor = DynamicCursor::new();
                }
                run
            }
        };
        let Some(run) = run else {
            return false;
        };
        self.rows += run.len as u64;
        *out = AckeeChunk {
            entities: run.entities.as_ptr().cast(),
            count: run.len as u32,
            column_count: self.columns.len() as u32,
            columns: self.columns.as_ptr().cast(),
            offset: run.offset as u64,
        };
        true
    }

    /// Stamps rows of the last run of query `index`.
    pub(crate) fn mark_changed(
        &mut self,
        index: usize,
        column: usize,
        first: usize,
        count: usize,
    ) -> usize {
        // SAFETY: as in `next`.
        let (world, ticks) = (unsafe { &*self.world }, self.ticks);
        match self.walks.get_mut(index) {
            Some(Walk::Chunks { chunks, at, .. }) => chunks
                .get_mut(*at)
                .map_or(0, |chunk| chunk.mark_changed(column, first, count)),
            Some(Walk::Cursor { query, cursor }) => {
                // SAFETY: as in `next`.
                let query: &DynamicQuery = unsafe { &**query };
                // SAFETY: as in `next`.
                unsafe {
                    world.query_dynamic_mark_changed(query, ticks, cursor, column, first, count)
                }
            }
            None => 0,
        }
    }

    pub(crate) fn resource(&self, index: usize) -> *mut c_void {
        self.resources
            .get(index)
            .copied()
            .flatten()
            .map_or(std::ptr::null_mut(), |p| p.as_ptr().cast())
    }
}

/// The host and world a parallel system's pieces share across the workers.
#[derive(Clone, Copy)]
struct Shared {
    host: *const ScriptHost,
    world: *const World,
}

// SAFETY: the pieces only read the host (its type records), and reach the world only through
// the system's declared queries, each piece through its own rows of the first one.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

/// A system's resource pointers, shared by its pieces.
struct Resources(Vec<Option<NonNull<u8>>>);

// SAFETY: a parallel system may only read its resources (refused at load otherwise), so its
// pieces share them read-only; a serial system's one call has them alone.
unsafe impl Send for Resources {}
// SAFETY: as above.
unsafe impl Sync for Resources {}

impl Resources {
    /// A copy for one piece. A method, so a closure captures the whole wrapper (and its `Sync`)
    /// rather than the bare vector inside it.
    fn copy(&self) -> Vec<Option<NonNull<u8>>> {
        self.0.clone()
    }
}

impl SystemRuntime {
    pub(crate) fn new(
        label: String,
        def: &SystemDef,
        queries: Vec<DynamicQuery>,
        trigger: TriggerState,
        resources: Vec<(DynamicResourceId, bool)>,
        abi_minor: u32,
    ) -> Self {
        Self {
            label,
            run: def.run,
            flags: def.flags,
            stage: def.stage,
            queries: Mutex::new(queries),
            trigger: Mutex::new(trigger),
            resources,
            alive: AtomicBool::new(true),
            abi_minor,
            last_nanos: AtomicU64::new(0),
            last_rows: AtomicU64::new(0),
            warned: AtomicBool::new(false),
        }
    }

    fn delta(&self, world: &World) -> f32 {
        stage_delta(world, self.stage)
    }

    /// Calls `run` once with a context for `state`.
    fn call(
        &self,
        state: &mut HostState,
        run: &mut SystemRun<'_>,
        piece: u32,
        pieces: u32,
        delta: f32,
    ) {
        state.system = (run as *mut SystemRun<'_>).cast();
        let context = AckeeSystemContext {
            api: &HOST_API,
            host: (state as *mut HostState).cast(),
            delta_seconds: delta,
            stage: self.stage,
            piece,
            piece_count: pieces,
        };
        // SAFETY: the module's `run`, called with a context valid for the call.
        let status = unsafe { (self.run)(&context) };
        state.system = std::ptr::null_mut();
        if status != ACKEE_OK && !self.warned.swap(true, Ordering::Relaxed) {
            ackee_core::log::error!(target: "script", system = %self.label, status, "a system's run failed");
        }
        let refused = state.take_refusals();
        if !refused.is_empty() && !self.warned.swap(true, Ordering::Relaxed) {
            ackee_core::log::warn!(
                target: "script",
                system = %self.label,
                "a system reached for an engine call it may not make (one that names an entity, or changes the world's shape); the call returned its default. Flag the system main-thread, or queue the change as a command."
            );
        }
    }

    /// Runs the system with a view of the world limited to its access.
    pub(crate) fn run_view(&self, view: &mut SystemWorld<'_>) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        let started = std::time::Instant::now();
        let Some(host) = view.resource::<ScriptHost>() else {
            return;
        };
        let host: *const ScriptHost = host;
        let ticks = view.ticks();
        // SAFETY: the world is reached only through this system's declared queries and resources
        // (and the time, which it declared too), its trigger's component, which its access names,
        // and the event log, which nothing writes beside a running layer.
        let (world, polled): (&World, _) = unsafe {
            let world = view.world_unchecked();
            let mut trigger = self.trigger.lock().unwrap_or_else(|p| p.into_inner());
            (world, trigger.poll(world, ticks))
        };
        let Some((fired, ticks)) = polled else {
            return;
        };
        let resources = Resources(
            self.resources
                .iter()
                .map(|&(id, write)| match write {
                    true => view.dynamic_resource_mut(id),
                    false => view.dynamic_resource(id),
                })
                .collect(),
        );
        let delta = self.delta(world);
        let mut queries = self.queries.lock().unwrap_or_else(|p| p.into_inner());
        for query in queries.iter_mut() {
            query.refresh_for(world);
        }
        let queries: &[DynamicQuery] = &queries;
        let shared = Shared { host, world };
        let piece = |piece: Option<usize>, count: usize| -> (ModuleCommands, u64) {
            #[allow(clippy::redundant_locals)]
            let shared = shared;
            // SAFETY: the host outlives the stage; the world is reached as above.
            let (host, world) = unsafe { (&*shared.host, &*shared.world) };
            // SAFETY: the parallel subset keeps engine calls off other entities and off the
            // world's shape, which is what lets the pieces and the layer's other systems run
            // beside this one.
            let mut state = unsafe {
                HostState::for_chunk(host, std::ptr::from_ref(world).cast_mut(), &self.label)
            };
            state.caller_minor = self.abi_minor;
            state.system_label = Some(self.label.clone());
            let mut run = SystemRun {
                world: std::ptr::from_ref(world),
                ticks,
                delta,
                walks: queries
                    .iter()
                    .enumerate()
                    .map(|(i, query)| Walk::Chunks {
                        query,
                        piece: if i == 0 { piece } else { None },
                        chunks: Vec::new(),
                        at: 0,
                        started: false,
                    })
                    .collect(),
                resources: resources.copy(),
                commands: self.flags & ACKEE_SYSTEM_COMMANDS != 0,
                columns: Vec::new(),
                rows: 0,
                events: &fired,
                only: None,
            };
            self.call(
                &mut state,
                &mut run,
                piece.unwrap_or(0) as u32,
                count as u32,
                delta,
            );
            (state.take_system_commands(), run.rows)
        };
        let results: Vec<(ModuleCommands, u64)> = if self.flags & ACKEE_SYSTEM_PARALLEL != 0
            && !queries.is_empty()
        {
            // SAFETY: as above; only counted here.
            let pieces = unsafe { world.query_dynamic_unchecked(&queries[0], ticks) }
                .split(PIECE_ROWS)
                .len();
            ackee_core::tasks::par_map((0..pieces).collect::<Vec<_>>(), |i| piece(Some(i), pieces))
        } else {
            vec![piece(None, 1)]
        };
        let rows = results.iter().map(|(_, r)| r).sum();
        let queues: Vec<ModuleCommands> = results
            .into_iter()
            .map(|(q, _)| q)
            .filter(|q| !q.is_empty())
            .collect();
        if !queues.is_empty() {
            view.commands()
                .push(move |world: &mut World| apply_queues(world, queues));
        }
        self.last_rows.store(rows, Ordering::Relaxed);
        self.last_nanos
            .store(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }

    /// Runs a main-thread system: alone, with the whole world and the whole API.
    pub(crate) fn run_exclusive(&self, host: &mut ScriptHost, world: &mut World) {
        self.run_exclusive_over(host, world, None);
    }

    /// [`SystemRuntime::run_exclusive`], over the rows of `only`'s entities when given: a
    /// client's re-simulation of the entities it predicts.
    pub(crate) fn run_exclusive_over(
        &self,
        host: &mut ScriptHost,
        world: &mut World,
        only: Option<&std::collections::HashSet<ackee_ecs::Entity>>,
    ) {
        if !self.alive.load(Ordering::Acquire) {
            return;
        }
        let started = std::time::Instant::now();
        let polled = self
            .trigger
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .poll_alone(world);
        let Some((fired, ticks)) = polled else {
            return;
        };
        let delta = self.delta(world);
        let resources: Vec<Option<NonNull<u8>>> = self
            .resources
            .iter()
            .map(|&(id, write)| match write {
                true => world.dynamic_resource_mut(id),
                false => world.dynamic_resource(id),
            })
            .collect();
        let world_ptr: *mut World = world;
        let mut queries = self.queries.lock().unwrap_or_else(|p| p.into_inner());
        let mut state = HostState::new(host);
        state.caller_minor = self.abi_minor;
        state.system_label = Some(self.label.clone());
        state.set_world(world_ptr);
        let mut run = SystemRun {
            world: world_ptr.cast_const(),
            ticks,
            delta,
            // Each walk reaches its query through a pointer, refreshed at every call: the
            // system may make archetypes between calls. The guard keeps them for the run.
            walks: queries
                .iter_mut()
                .map(|query| Walk::Cursor {
                    query: std::ptr::from_mut(query),
                    cursor: DynamicCursor::new(),
                })
                .collect(),
            resources,
            commands: self.flags & ACKEE_SYSTEM_COMMANDS != 0,
            columns: Vec::new(),
            rows: 0,
            events: &fired,
            only: only.map(std::ptr::from_ref),
        };
        self.call(&mut state, &mut run, 0, 1, delta);
        let rows = run.rows;
        drop(run);
        drop(queries);
        let queue = state.take_system_commands();
        state.set_world(std::ptr::null_mut());
        host.finish(world, state);
        if !queue.is_empty() {
            world
                .commands()
                .push(move |world: &mut World| apply_queues(world, vec![queue]));
        }
        self.last_rows.store(rows, Ordering::Relaxed);
        self.last_nanos
            .store(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
}

/// Applies module command queues in order, despawning through the script host when the world
/// has one (so behaviours end their play and children go too).
pub(crate) fn apply_queues(world: &mut World, queues: Vec<ModuleCommands>) {
    for queue in queues {
        if world.resource::<ScriptHost>().is_some() {
            world.resource_scope::<ScriptHost, _>(|world, host| {
                queue.apply(world, &mut |world, entity| {
                    host.despawn(world, entity);
                });
            });
        } else {
            queue.apply(world, &mut |world, entity| {
                world.despawn(entity);
            });
        }
    }
}
