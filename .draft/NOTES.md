# Phase 15 draft: All Cores

> **These are working notes, kept as they were written.** Phase 15 has since been built and
> merged, so "nothing here is compiled" below describes the day they were drafted and not the
> tree: the schedule, `SystemAccess`, the worker pool, parallel components (ABI 1.9) and render
> extraction are all in. What is still a plan is the render thread at the end, which became
> **Phase 22** in `docs/ROADMAP.md`; the measurements for it here are the ones the roadmap
> cites. For how the threads work today, read `docs/book/src/threads.md` and
> `docs/adr/0034-parallel-schedule.md`.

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

---

# 15g-15k drafts: the rest of the phase

Drafted after 15f, with 15a-15f verified by CI. Nothing here is compiled. These are sketched
together because they share one question — *what is still a barrier, and what does removing it
cost* — and because 15j is large enough that the ones before it should be shaped around it.

## 15g: parallel iteration in hot systems

Everything declared so far walks its query serially inside a layer. 15c built `split`,
`par_for_each` and `par_map` and nothing uses them yet. This milestone spends them.

The roadmap's list, with what each actually needs:

| System | Shape | Notes |
|---|---|---|
| animators | `query::<&mut Animator>` | straight `par_for_each`; sampling is per-entity and touches nothing shared |
| sprite animators | `query::<(&mut SpriteAnimator, &mut Sprite)>` | same |
| particle emitters | `query::<(Entity, &Transform, &mut ParticleEmitter)>` | the emitter's RNG must be seeded from the chunk offset, not from a walk counter, or two thread counts diverge |
| `propagate_transforms` | per root subtree | the hard one, below |
| draw-list culling | `renderer.rs` | `par_map` then the existing stable sort; the sort is what keeps it byte-identical |
| per-view shadow culling | `renderer.rs` | one task per view, then per-view chunks |
| Downlevel cluster binning, Downlevel foliage culling, terrain LOD per tile | | same pattern, all Downlevel-only paths that CI covers through `downlevel-gl` |

**`propagate_transforms` is the one to think about.** Today it is a single explicit stack over
roots and orphans, and mid-walk it does `world.insert(entity, GlobalTransform(global))` for
entities that have none — a structural change *inside* the traversal, which is why the roadmap
says "inserting through commands instead of mid-walk". Splitting it per root subtree is correct
only because subtrees are disjoint; the insert has to be queued, which means an entity that
gains a `GlobalTransform` this frame gets it at the end of the stage rather than during the
walk. `PostUpdate` ends right after, and `net smooth` (which reads `GlobalTransform`) runs
*after* transforms — so this changes what `net smooth` sees on the first frame of a new
hierarchy entity. That needs a test before it needs an implementation.

Cheap first cut: parallelise the three animation walks and the draw-list cull, leave
`propagate_transforms` alone, and measure. If the transform walk is not hot, it does not earn
the risk.

**Done when:** `many_entities` shows a real drop (the roadmap wants 2.5x overall by the end of
the phase, but that number belongs to 15j — this milestone should record its own), and every
parity screenshot is unchanged.

## 15h: parallel physics

`rapier3d` exposes a `parallel` feature (confirmed in its manifest); `ackee_physics` currently
takes only `debug-render`, and `deterministic` maps to `rapier3d/enhanced-determinism`.

The whole milestone is one question: **is rapier's parallel solver bit-stable?** The roadmap
already says what to do if not — `[physics] deterministic` and replays force the serial solver,
and the item records that. So:

1. Add the feature, run it on the engine pool through `tasks::install` so rapier's rayon calls
   land on our threads rather than its global pool.
2. `Physics::world_hash` after 3600 ticks on 1 and 8 threads. This is the test that decides the
   milestone, and it should be written first.
3. If they differ: gate the parallel solver off whenever `deterministic` is set or a replay is
   running, and write the finding into `docs/ROADMAP.md` rather than leaving it in a commit.

Note the determinism CI step pins `0x11cf10ecc8fda705` and has not moved across 15a-15f. If it
moves here, that is the answer, not a bug to chase.

## 15i: parallel script dispatch, ABI 1.9

The ABI is at minor 8 (`ACKEE_API_VERSION_MINOR`), extensions are read when
`abi_minor >= ACKEE_MODULE_EXT_MINOR`, and `AckeeComponentExt` already grows by ABI version
with `// ----- ABI 1.x ---` sections — so adding a `flags` field at the end and reading it when
`abi_minor >= 9` is the established pattern, not new ground.

- `ACKEE_COMPONENT_PARALLEL` in `flags`; `#[component(parallel)]` in the Rust SDK,
  `ACKEE_REGISTER(Type, ackee::parallel)` in C++.
- For a parallel type the host runs `on_tick` / `on_fixed_tick` over its entities in row
  chunks, each worker with its own `HostState` whose API is the parallel-safe subset: reads of
  the own entity, writes to the own entity's transform and fields, queries; engine requests
  (spawn, despawn, sounds, events, log) **queued per worker and merged in entity order**, which
  is the same trick as the stage's per-system command queues.
- Anything else returns the default and logs once per type. "Once per type" matters — a refused
  call inside a per-entity tick would otherwise flood.
- Serial types run as today, after the parallel ones. Graph components stay serial.

**The risk the roadmap names is real:** a C++ module with a `static` in `on_tick` races the
moment its type opts in. The flag is per type and opt-in, and the book has to say why in the
same breath as how.

**Tests:** the probe modules gain a `Parallel` component in both languages; identical reports
on 1 and N threads; a refused call logged; hot reload of a parallel type keeps its properties.
This milestone is where `cpp-sdk` and `cpp-sdk-linux` stop being skippable CI steps.

## 15j: render extraction and the render thread

The big one, and the reason it is last. `renderer.rs` is 4,545 lines and every 13x milestone
rewrote part of it.

Two steps, and **they must be separate commits**:

1. **`extract(&World) -> FramePacket` / `draw(&FramePacket)`.** This step changes no pixels and
   is verifiable on its own: parity screenshots must be byte-identical before and after. In our
   favour, `render_world(&mut self, world: &World)` already takes the world by shared
   reference, so extraction has no new borrow to invent — it is a matter of moving what the
   draw path reads out of the world and into a packet.
2. **The render thread.** Frame N draws while the main thread simulates N+1, behind
   `[window] pipelined_rendering` (on by default). `Renderer` splits into a `Send + Sync` assets
   half (meshes, textures, materials, terrain and foliage uploads) that stays in the world, and
   a frame half owned by the render thread. Headless runs, the editor and tests stay
   synchronous — which is what keeps screenshots byte-identical and replays frame-exact, and
   which means CI's `parity` step does not exercise the threaded path at all. Something else
   has to: a windowed smoke test, or a pipelined headless mode used by one test.

**Watch for:** uploads go through the queue from any thread, so the assets half has to be
genuinely `Sync` rather than "`Sync` because nothing calls it yet". And the profiler gains a
render-thread track, which the editor panel already handles since 15a groups by thread.

## 15k: cooking, tools, and the writing up

- `ackee cook` cooks in parallel with deterministic output order — `cook.rs` has a plain
  `for (name, path) in files` loop, so this is `tasks::par_map` over the file list and writing
  the results in the original order.
- `ackee_bake` moves off its own `into_par_iter` onto the shared pool (`tasks::install` around
  the existing call is enough — rayon's nested calls then use our threads).
- The editor's background jobs use the pool.
- Book chapter "Threads": which systems run where, how to declare access, the parallel component
  flag, `ACKEE_THREADS` and `[engine] threads`. **Generate the systems table from
  `Schedule::describe`** rather than writing it by hand, or it is stale within a milestone.
- An ADR for the parallel schedule, and `docs/ARCHITECTURE.md` section 7 plus ADRs 0008 and 0010
  updated — 0008 is the "single-threaded by decision" record and needs superseding language,
  not deletion.

## What the phase's "done when" still needs

Reading the roadmap's list against where we are:

- `ACKEE_THREADS=1` vs default, every parity sample, dynamic and packaged — **needs
  `scripts/ci-local.sh` to run parity both ways.** It does not today. That is a change to the CI
  script, and it belongs in whichever milestone first makes the thread count matter for a
  sample (15g).
- The 2.5x on `many_entities` — that example does not exist yet
  (`crates/ackee_engine/examples/many_entities.rs`). It should be written early, in 15g, so
  every later milestone can be measured against it rather than argued about.
- Miri and `wasm-check` staying green — both already pass and are cheap; keep them in the
  necessary set for any milestone touching `ackee_core`, `ackee_ecs` or the pool.

## What 15j turned up: the render thread needs a decision, not just work

The extraction landed and is verified byte-identical. The render thread is **not** done, and
this is what the work on it found.

### `Renderer` is already `Send`

A probe (`assert_send::<Renderer>()`) compiles. wgpu 30's `Device`, `Queue` and
`Surface<'static>` are all `Send + Sync`, and nothing else in the struct is not. So the
roadmap's premise — that `Renderer` has to be split into a `Send + Sync` assets half and a
frame half before anything can move — is **not** what blocks a render thread. The whole
renderer can cross threads today.

### What actually blocks it: the renderer is a world resource, 67 call sites deep

`App::step` already does the right shape:

    self.world.resource_scope::<Renderer, _>(|world, renderer| renderer.render_world(world))

`resource_scope` takes the resource *out* of the world and puts it back, so handing it to a
thread instead is a two-line change. The problem is what happens in between.

For frame N's draw to overlap frame N+1's simulation, the renderer must be **absent from the
world while the schedule runs**. But the schedule uploads to it: `ui images` loads textures,
`asset hot reload` reloads meshes and textures, terrain streaming and foliage upload tiles,
particles allocate buffers. Those 67 `resource::<Renderer>()` / `resource_mut::<Renderer>()`
sites would see `None` for the whole frame.

Wait for it back before the schedule and send it after, and the renderer is never absent —
but then nothing overlaps, and the pipelining is a no-op.

So the split the roadmap asks for is necessary after all, for a different reason than it gives:
not because `Renderer` cannot move, but because **the world needs an upload-facing half that
stays behind**. The line to cut along is the one the call sites already draw:

- **stays in the world** — meshes, textures, materials, terrain and foliage uploads, the
  handle pools they hand out, `size()`, the caps. Everything the 67 sites touch.
- **goes to the thread** — the surface, the encoder, the pipelines, the passes, the per-frame
  targets and the GPU timer.

Both halves need the `Device` and `Queue`, which are `Send + Sync` and can simply be shared
through an `Arc`. That is the piece of good news: the split does not have to divide the GPU
handles, only the state built on them.

### The other half: the packet still borrows

`FramePacket` borrows the skinned mesh renderers, the particle emitters and the UI canvas. A
thread needs it owned, which means cloning per frame: the joint matrices (10,000 characters ×
30 `Mat4` is 19 MB a frame — too much to clone naively, so the skinning palettes want to be
uploaded during extraction and referenced by handle instead), the live particles, and the UI
command list.

**Deliberately not done yet.** Owning the packet costs those clones every frame and buys
nothing until there is a thread to send it to, so adding it now would be a straight regression
on `many_entities` for an unused capability.

### What should happen next

One commit that cuts `Renderer` in two along the line above, with the `Device` and `Queue`
shared and **no thread yet** — verifiable the same way the extraction was, by parity being
byte-identical. Then the thread, behind `[window] pipelined_rendering`, with headless, the
editor and the tests staying synchronous.

That first commit is the large one, and it is the one that touches `renderer.rs` everywhere. It
should not be rushed in beside other work.

### Measured, after actually opening it up

`renderer.rs` is 5,270 lines inside a 20,943-line crate. The fields that would move to the
world-facing half are referenced **about 200 times** inside that one file (`self.device` 71,
`self.queue` 44, `self.caps` 27, the five pools 56 between them), and there are **116** places
where one half would reach across to the other. The good news is the coupling is contained: **no
module outside `renderer.rs` takes a `&Renderer`**, so this does not spread across the crate's
other fifteen modules.

### The thing that makes it bigger than the field count suggests

The draw does not merely *read* the pools — it **resolves through them**:

```rust
let skinned: Vec<_> = content.skinned.iter()
    .filter(|(_, _, r)| self.materials.contains(r.material)
        && self.meshes.get(r.mesh).is_some_and(|m| m.skin_buffer.is_some()))
```

Every draw item is filtered against the pools and then resolved handle → GPU resource at draw
time. So splitting the pools off the draw half is not a matter of moving fields; **extraction has
to resolve handles into GPU resources** and the packet has to carry those instead.

That is possible, and it is the piece of luck this design needs: wgpu's `Buffer`, `Texture`,
`TextureView` and `BindGroup` are `Arc`-backed and `Clone + Send + Sync`. A packet can carry
cloned resources without copying any GPU memory, which also disposes of the 19 MB-a-frame skin
palette clone the earlier note worried about — the palettes get uploaded during extraction and
the packet carries offsets.

### The prerequisite nobody wrote down

For frame N's draw to overlap frame N+1's simulation, the renderer must be absent from the world
while the schedule runs. Whether a system can tolerate that is exactly the question
`SystemAccess` answers: a system that does **not** declare `resource_mut::<Renderer>()` provably
does not touch it.

But that only helps for systems that declare *at all* — and today most engine systems are still
exclusive, which means "may touch anything", which means "may touch the renderer". So:

**The render thread's real prerequisite is more systems declaring their access**, not just the
renderer split. `scripts`, `engine requests`, `ui images`, `net ids`, `asset hot reload` and the
terrain systems are the ones that would have to declare before the schedule could run with the
renderer away — and several of them upload, so they would have to defer those uploads into a
queue drained when the renderer comes back.

That reframes what is left. It is not one commit on `renderer.rs`; it is:

1. the packet stops borrowing — extraction resolves handles to cloned wgpu resources and uploads
   the skin palettes, so the draw no longer needs the pools (verifiable alone, by parity);
2. `Renderer` splits into an assets half and a frame half, sharing `Device` and `Queue` through
   an `Arc` (verifiable alone, by parity, no thread yet);
3. enough of the remaining engine systems declare their access that a frame's worth of schedule
   can run with the renderer away, with their uploads deferred;
4. the thread itself, behind `[window] pipelined_rendering`, with headless, the editor and the
   tests staying synchronous — which means CI's `parity` step does **not** cover the threaded
   path, and something else has to.

Each of 1, 2 and 4 is a milestone's worth of work. Step 3 is most of another 15e.
