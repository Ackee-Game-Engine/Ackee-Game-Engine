# Phase 15 draft: All Cores

Drafted on `phase-15-all-cores` off main (ac76431, Phase 13h merged). Nothing here is
compiled. CI is held until every item below is in the tree — this phase is split across
commits 15a..15j on one branch rather than a PR per milestone.

The engine has been single-threaded by decision since ADR 0008. Phase 15 does not throw that
away: it keeps the *observable* behaviour of the single-threaded schedule — run order,
change ticks, command order, screenshots, replays, the determinism hash — and buys
concurrency only where the engine can prove two systems cannot see each other.

## The order of the commits

| | Item | Touches |
|---|---|---|
| 15a | Thread pool (`ackee_core::tasks`), profiler thread names | `ackee_core`, player/editor/server wiring |
| 15b | Declared access in the ECS: `Access` public, `SystemAccess`, `World: Sync`, `SystemWorld` | `ackee_ecs` |
| 15c | `QueryIter::split` and `par_for_each` | `ackee_ecs` |
| 15d | Parallel stage execution | `ackee_engine/src/schedule.rs` |
| 15e | Access declarations: the systems that are ready | `ackee_scene`, `ackee_engine`, `ackee_net` |
| 15f | Access declarations: the three `net` systems | `ackee_engine/src/netplay.rs` |
| 15g | Parallel iteration in hot systems | engine, render, terrain |
| 15h | Parallel physics | `ackee_physics` |
| 15i | Parallel script dispatch, ABI 1.9 | `ackee_script_api`, `ackee_script_host`, both SDKs |
| 15j | Render extraction and the render thread | `ackee_render`, `ackee_player` |
| 15k | Cooking and tools on the pool, book chapter, ADR | `ackee_cli`, `ackee_bake`, docs |

15a-15d are the spine: nothing else can land without them. 15j is the one that touches
`renderer.rs` (4,545 lines, every 13x milestone rewrote part of it), so it goes last, when
Phase 13's own renderer churn is behind us.

15e and 15f were one item in the roadmap. They are split because they are different kinds of
work: 15e annotates systems that already fit the model, 15f restructures three that do not
(see "Some of the named systems are not annotations" below). Splitting them keeps the
`interpolation` / `net input` pair the roadmap expects as a stated goal of 15f rather than a
silent omission from 15e.

## 15a: the pool

`ackee_core::tasks`, one rayon `ThreadPool` per process behind a `OnceLock`.

- Size: `ACKEE_THREADS` (env, wins), then `tasks::configure(n)` from `[engine] threads` in
  `ackee.toml`, then `available_parallelism() - 1`, clamped to at least 1. The minus one is
  deliberate: the main thread is a worker in everything that matters, and oversubscribing a
  6-core machine costs more in context switches than it buys.
- `configure` must run before the first `pool()`; it returns `Err` if the pool is already
  built, so a late call is a loud bug rather than a silently ignored setting.
- Threads named `ackee-worker-N`, and each calls `profile::name_thread` on start, so the
  Chrome trace gets `thread_name` metadata rather than bare numeric tids.
- `scope`, `join`, `install`, `par_chunks`. Everything else stays behind `rayon::prelude`
  at the call site.
- wasm32: rayon is `cfg(not(target_arch = "wasm32"))`; every entry point has an inline
  twin, so `wasm-check` compiles and single-threaded semantics are the wasm semantics.
- The VFS I/O pool (`ackee-io-N`, 2-4 threads) stays where it is. A blocking `read` must
  never sit on a compute worker — that is exactly the deadlock rayon is famous for.

## 15b: what a system says it touches

Today a system is `Box<dyn FnMut(&mut World)>` and says nothing. The schedule cannot know
whether two of them conflict, so it cannot run them together.

```rust
SystemAccess::new()
    .reads::<Transform>()
    .writes::<Velocity>()
    .resource::<Time>()
    .resource_mut::<Renderer>()
    .commands()
```

- `exclusive()` is the default when nothing is declared, so every system in the tree today
  keeps working unchanged and becomes a barrier. Opting in is per system.
- Debug builds check every query and resource fetch against the declaration and panic with
  the system's label. Release builds trust it — that is the risk the roadmap names, and the
  mitigation is that CI runs the tests in debug.
- `World: Sync` needs the non-`Send` map behind a cell that records its owning thread and
  panics from any other. Nothing in the tree uses `insert_non_send` today, so this is free
  now and stays honest later.
- Each system gets its `this_run` tick assigned *before the stage starts*, in sorted order.
  If ticks were taken as systems happened to finish, `Changed<T>` would depend on timing and
  replays would drift. This is the single most important line in the phase.

## 15c: splitting a query

`QueryIter::split(chunk_size)` cuts by archetype and then by row range, never across an
archetype boundary, so a chunk is a contiguous slice of one table. `par_for_each` maps over
the chunks on the pool. Collecting results keeps chunk order and concatenates, so anything
built from a parallel walk (draw lists, cull results) comes out in the order a serial walk
would have produced. Byte-identical screenshots depend on this.

## 15d: the stage

Systems with a declaration go on the pool; the sort keeps `before`/`after` and **adds an
edge for every conflicting pair in insertion order**, earlier first. That is what makes a
parallel run and a serial run agree: conflicts are resolved the way the single-threaded
engine already resolved them, by insertion order.

Per-system command queues, merged in run order at the end of the stage — not in completion
order. `ACKEE_THREADS=1` runs the same schedule serially and must give the same everything.

Duplicate labels are rejected. Today the first match wins silently and `ScriptPlugin`
registers duplicates; that has to be fixed in the same commit or the new check fires on
startup.

## Watch for

- The existing schedule tests capture `Rc<RefCell<..>>`, which stops compiling the moment a
  system must be `Send`. Rewrite with `Arc<Mutex<..>>` in 15d.
- rapier's parallel solver may not be bit-stable. If `world_hash` after 3600 ticks differs
  between 1 and 8 threads, `[physics] deterministic` and replays force the serial solver and
  the roadmap item records that. Do not ship a "mostly deterministic" default.
- C++ modules with statics in `on_tick` will race the moment a type opts into
  `ACKEE_COMPONENT_PARALLEL`. The flag is opt-in per type and the book says why.
- Profiler scope order stops matching execution order once threads interleave. Scopes carry
  a thread id already; the panel has to group by it rather than assume one track.

---

## What 15a-15d turned up, for 15e onwards

The spine is in and green. Three things the plan above did not know:

### `SystemWorld` has no `get_mut`, and several engine systems want one

Every method on the view takes `&mut self`, so a system cannot hold a resource borrow across
a component pass. `net_smooth` does exactly that (it holds `&mut ClientSession` while walking
`Transform`), and `capture_interpolation` wants to walk parents per row while writing
`Interpolated`. Two ways out, and 15e has to pick one before it converts anything:

- **`get_mut` on the view**, marking the change tick through the column's tick cells (they are
  already `UnsafeCell`s, and `ticks_ptr` already reaches them from a shared borrow). Cheap, and
  unblocks the per-entity systems.
- **Copy out, pass, write back** — which is what `net_smooth` already does for its entries.
  No new API, more churn per system.

Probably both: `get_mut` for the hierarchy walkers, copy-out for the session systems.

### Some of the named systems are not annotations, they are rewrites

`net_input` calls `world.remove_resource::<ClientSession>()` and puts it back — a structural
change to the resource map, which a declared system may not make while others run. Converting
it means either keeping the session in place (and reworking `apply_tick_replay` to borrow
rather than own) or leaving `net input` exclusive and losing the `interpolation` ‖ `net input`
pair the roadmap expects. The honest order is: convert `interpolation`, `animation fixed`,
`terrain colliders`, `animation and particles`, `ui images` and `net ids` first, and treat the
three `net` systems as their own piece of work.

### `world_transform` needs a reader that is not `&World`

It walks parents through `World::get`. Rather than duplicating the walk for the view, make it
generic over a small trait (`transform(entity)`, `parent(entity)`) implemented for both
`World` and `SystemWorld`. Everything in `ackee_scene::hierarchy` that a parallel system wants
goes through that.

### The layer rule had to change from what the roadmap says

The roadmap says conflict edges are added "in insertion order". That is right only while every
system is exclusive. With `c.before(a)` and `a` inserted first, an insertion-order conflict
edge `a -> c` contradicts the explicit `c -> a` and the sort panics on a cycle — and that
exact pattern is in the tree today. The rule that works: settle the serial order from
`before` / `after` alone, then take conflict edges **along that order**. Same result wherever
the roadmap's rule applies, no cycles anywhere else. `docs/ROADMAP.md` should say so when 15
is written up.

---

## What 15e turned up

The declarations are in and checked, and **no two of them share a layer yet**. Every system the
roadmap expected to pair has an exclusive one between it and its partner:

| Expected pair | What is in the way |
|---|---|
| `interpolation` ‖ `net input` | `net input` is exclusive — 15f |
| `animation fixed` ‖ `terrain colliders` | `ragdoll drive` sits between them and writes both `Animator` and the physics world |
| `animation and particles` ‖ `ui images` ‖ `net ids` | both of the others are still exclusive |

`ui images` inserts a resource (`UiTextures`) and `net ids` inserts a component, and neither is
allowed while other systems hold views — a resource map that rehashes under a live borrow is
exactly the race the declarations exist to stop. Both need their insert hoisted (a `UiTextures`
inserted at startup; net ids assigned through commands) before they can be declared, and the
second changes when an id becomes visible, so it wants the parity suite.

`animation fixed` ‖ `terrain colliders` needs `terrain colliders` moved **before** `ragdoll
drive`, which reorders two mutations of the physics world and can move the determinism hash.
Not a change to make on the way past. `crates/ackee_engine/tests/schedule_layers.rs` records
the current layout so that whoever does it sees the test fail and knows why.

So the first real concurrency lands in 15f, not 15e. That is worth saying plainly in the phase
write-up rather than implying 15e speeds anything up: what 15e buys is that six systems now
state what they touch and are checked against it every time the stage runs.

---

# 15f draft: the three net systems

Drafted while 15a-15e's CI waits for the machine. Nothing here is compiled.

`net input`, `net smooth` and `net send` were left out of 15e because each takes the world
whole. Reading them properly, they are three *different* problems, and only one of them is
hard.

## `net input` is not a rewrite at all — 15e already fixed it

It looks structural: the client branch does `remove_resource::<ClientSession>()`, works, then
`insert_resource(session)`. But nothing observes the session's absence. The removal is there
for one reason: it needs `&mut ClientSession` **and** `&mut World` at the same time, to call
`apply_tick_replay`, which mutates `Input`. That is exactly the borrow that
`SystemWorld::with_resource_mut` was added for in 15e.

    world.with_resource_mut::<ClientSession, _>(|session, view| {
        ...
        apply_tick_replay(view, tick);
        ...
    });

`apply_tick_replay` nests the same shape one level down (`TickInputReplay` held while `Input`
is written), which works because the inner view is a `SystemWorld` too. Both keep their
early-return-when-absent behaviour, because `with_resource_mut` returns `None` without calling
the body when the world has no such resource.

**What it declares: resources only.** `ServerSession`, `ClientSession`, `TickInputReplay` and
`Input` written; `InputMap` and `LocalView` read. No components at all.

That is the interesting part. `interpolation` declares components only (`Transform`, `Parent`,
`Interpolated`). The two cannot conflict, and they are adjacent in `FixedUpdate` with nothing
between them. **`interpolation` ‖ `net input` is the roadmap's expected pair, and it falls out
of 15f for free** — the first two engine systems that actually run at the same time.

## `net smooth` is structural, and the deferral is safe

It genuinely inserts and removes a component: `GlobalTransform` on smoothed entities, as a
render-time override, plus the `had` / `ours` bookkeeping that remembers whether the smoothing
owns that component so it can take it away again. Adding a component moves the entity between
archetypes, which a declared system may not do while a layer runs, so both go through the
command queue and land when the stage applies them.

The question is who would notice the delay. Between `net smooth` and the end of `PostUpdate`
there is only `net send`, and **`net send` never reads `GlobalTransform`** — it replicates
`NetId`, `Replicated`, `PrefabSource` and the registry's component values. The renderer runs
after the schedule, and therefore after commands. So the override still reaches the frame it
was computed for, and nothing in between sees a different world.

One thing to get right: `had` is read *before* the insert is queued, and `ours` is set from it.
Under deferral the read still happens at the same point in the same frame, so the bookkeeping
is unchanged — but a second pass over the same entity **within one frame** would now see the
stale `has::<GlobalTransform>`. There isn't one today (each entity appears once in
`session.smoothing`), and a test should pin that rather than leave it to inspection.

## `net send` cannot declare what it reads

This is the real one, and it is not about borrows. `server_send` walks the
`ReplicationRegistry` and reads **whatever component types the registry was built from** —
decided at runtime, from the scene and the loaded modules. A `SystemAccess` is a static list of
types. There is no list to write.

Three ways out, in order of how much I like them:

1. **`SystemAccess::reads_all()`** — an access that allows reading any component and conflicts
   with any writer, but not with another reader. Honest about what replication does, keeps the
   checking meaningful for everything else, and is a small addition to `Access` (a flag beside
   `exclusive`, with `allows_read` returning true and `conflicts_with` treating it as a read of
   everything). Replication is not the only thing that will want it — reflection-driven
   inspectors and the save system read by descriptor too.
2. Have the registry publish its component ids and resolve them into the `Access` when the
   stage sorts. More precise, but the registry can change when a module hot-reloads, and the
   access is resolved once — a reload would silently widen what the system reads past what it
   declared. Rejectable on that ground alone.
3. Leave `net send` exclusive. Costs nothing today (see below) and is where it starts.

## The roadmap's other expected pair is not reachable

`net smooth` ‖ `net send` cannot happen however `net send` is declared: both write
`ClientSession` (smoothing bookkeeping on one side, ack and input encoding plus `stats` on the
other). Conflicts are decided statically from the declarations, so the fact that the two
branches are never both live on one host does not help. This is the same shape as `animation
fixed` ‖ `terrain colliders` in 15e — the roadmap's expected pairs were written before anyone
looked at what the systems share.

So 15f should promise exactly one pair, and say so.

## Order of work

1. `net input` through `with_resource_mut`, plus `apply_tick_replay` on `&mut impl WorldView`.
   Declare it, and assert in `tests/schedule_layers.rs` that it shares a layer with
   `interpolation`.
2. `net smooth`: the two structural calls through `commands()`, declaration, and a test that a
   smoothed entity's `GlobalTransform` is right by the time the frame renders.
3. `net send`: `reads_all()` if it earns its place, otherwise leave it exclusive and record why
   here. The three remaining net systems (`net receive`, `net interpolate`, `net tick`) are the
   same family and are **not** in this milestone; `net interpolate` writes `Transform` on remote
   entities and removes `GlobalTransform` too, so it will want the same treatment.

## Watch for

- `net_smooth` re-fetches `ClientSession` after the component pass purely to put the entries
  back. With `with_resource_mut` the session is held throughout and that second fetch goes
  away — which also removes the window where the two fetches could disagree.
- The parity samples include a networked one (`net_arena`). Anything here that changes when a
  `GlobalTransform` appears will show up there before it shows up in reasoning.
- `ragdoll::discard_commands` inside `client_send` writes `Ragdoll`, so `net send`'s
  declaration is not resources-only even before the replication reads.

## What 15f turned up

The draft was right about all three, and wrong about one thing that mattered.

**`net input` needed no rewrite**, exactly as predicted — `with_resource_mut` absorbed the
`remove_resource` / `insert_resource` pair, and `apply_tick_replay` nests the same shape one
level down. But declaring it was not enough to get the pair: `net input` carried an explicit
`.after(INTERPOLATION)`, and an explicit edge beats any argument about conflicts.

That turns out to be the interesting part of this milestone. The declarations **prove** the two
share nothing — `interpolation` touches components only, `net input` resources only — so the
order between them is not observable and the edge is provably redundant. Dropping it is a
different kind of change from reordering `terrain colliders` past `ragdoll drive`: there the
systems genuinely share the physics world, so the order is real. Here the machinery tells us
the constraint was never load-bearing.

**There are probably more of these.** Every `before` / `after` in `game::labels` predates the
declarations and was written when the only way to reason about two systems was to think about
it. Each one that connects two declared, non-conflicting systems is a layer that could merge.
Worth a pass of its own once more systems are declared — but each needs the same argument made
explicitly, not a blanket removal.

**`net smooth`'s deferral is safe, and now checked rather than argued.** The replication
registry's sources are `Transform`, `Velocity`, `CharacterController`, `Animator`, `Ragdoll`
and the scripted types with `replicated` fields — none of them read `GlobalTransform`. And
`tests/net_prediction.rs` already reads `GlobalTransform` off a corrected entity after a full
frame and expects the smoothed value, so the existing suite pins the timing: the queued insert
lands inside its own frame. It passes.

**`net send` stays exclusive**, for the reason the draft gave, and the code now says so where
someone would look. `reads_all()` was not added: it would buy nothing today, because `net send`
and `net smooth` both write `ClientSession` and conflict however either is declared. It earns
its place the first time something reads by descriptor *and* has a plausible partner.
