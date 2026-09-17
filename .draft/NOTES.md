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
