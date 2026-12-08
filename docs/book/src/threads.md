# Threads

The engine uses every core it is given, and produces the same frame whether it was given one
core or sixteen. That second half is not a nice-to-have: replays, the C++/Rust parity reports
and the determinism hash all depend on it, and CI checks it by cooking and rendering every
sample twice.

## How many threads

In order of precedence:

1. `ACKEE_THREADS`, if it is a number of at least 1.
2. `[engine] threads` in `ackee.toml`, or `--threads` on the player and the server.
3. Available parallelism minus one — the calling thread does its share.

```toml
[engine]
threads = 8
```

**`ACKEE_THREADS=1` means no pool at all.** Work runs inline on the calling thread: same thread,
same thread-locals, same order. It is not "the parallel engine with one worker" but the
single-threaded engine, which is what makes it something to compare against.

Disk reads stay on their own small pool (`ackee-io-N`) and never occupy a compute worker; a
blocking read parked on one would hold a core the frame is waiting for.

## What runs beside what

A system that takes the whole world can do anything, so the schedule has to run it alone. A
system that **declares** what it touches can be proved not to collide with its neighbours, and
those run together.

Each stage has two orders. The **serial order** comes from `before` and `after` alone, and is
what the stage means: the order commands merge in, the order change ticks are handed out in,
and what one thread runs. **Layers** come from that order plus the declarations — walking the
serial order, each system lands in the first layer after everything earlier it must follow or
could see.

`cargo run -p ackee_engine --example describe_schedule` prints the current schedule. These
are a few of the fixed step's systems, the rest left out and the layers numbered without them:

```text
FixedUpdate
  layer 0
    interpolation [Transform, Parent, Interpolated]
    net input [InputMap, LocalView, ServerSession, ClientSession, TickInputReplay, Input]
  layer 1
    scripts fixed [exclusive; Renderer]
  layer 2
    animation fixed [Animator, FixedTime]
  layer 3
    ragdoll drive [exclusive]
  layer 4
    terrain colliders [Terrain, TerrainStream, TerrainFoliage, StreamingSource, Camera,
                       CharacterController, RigidBody, Transform, Parent, Physics]
  layer 5
    physics [exclusive]
```

(The real dump prints each type's full path; they are shortened here.)

`interpolation` and `net input` share a layer because one touches components only and the other
resources only, so neither can observe the other. `scripts fixed` is exclusive — gameplay can do
anything — so it is a barrier, and everything after it is in a later layer. It also says that it
reaches the renderer; see below.

Being declared is not the same as gaining concurrency. `animation fixed` and `terrain colliders`
both declare, and still cannot pair: `ragdoll drive` sits between them and writes both the
animators and the physics world.

## Declaring a system

```rust
use ackee_ecs::SystemAccess;
use ackee_engine::schedule::{Stage, parallel_system};

app.add_system_to(
    Stage::Update,
    parallel_system(
        SystemAccess::new()
            .writes::<Health>()
            .reads::<Poison>()
            .resource::<Time>()
            .commands(),
        |world: &mut ackee_ecs::SystemWorld<'_>| {
            let dt = world.resource::<Time>().map_or(0.0, Time::delta_secs);
            for (health, poison) in world.query::<(&mut Health, &Poison)>() {
                health.0 -= poison.rate * dt;
            }
        },
    )
    .label("poison"),
);
```

In a debug build every query and resource fetch is checked against the declaration, and reaching
for something undeclared panics naming the system. Release builds take the declaration at its
word, so run your tests in debug.

Two things a declared system may **not** do, because they change the world's shape while other
systems are reading it: spawning or despawning, and adding or removing a component. Both go
through `world.commands()`, which the stage applies once every system has finished — in serial
order, so a command means the same thing at any thread count.

`SystemWorld::with_resource_mut` hands out a declared resource *and* the rest of the view at
once, for a system that has to hold one while it walks components.

## Systems that reach the renderer

The renderer is **guarded**: an app's schedule, and the game schedule, will not let a system
touch it without saying so, because its drawing half is what a render thread takes while the
next frame's systems run. A system that takes the whole world names the renderer when it is
added:

```rust
use ackee_engine::render::Renderer;
use ackee_engine::schedule::{Stage, system};

app.add_system_to(
    Stage::Update,
    system(|world: &mut ackee_ecs::World| {
        if let Some(renderer) = world.resource_mut::<Renderer>() {
            renderer.set_environment_intensity(0.5);
        }
    })
    .label("dim the sky")
    .resource_mut::<Renderer>(),
);
```

In a debug build, one that does not panics the first time it reaches for the renderer, naming
itself — whether or not the world has a renderer at all, so the mistake shows up in a headless
test rather than as a frame that quietly skipped its work. A declared system is held to its
declaration the same way. `app.add_system` with a bare closure is fine for anything that leaves
the renderer alone.

Whether the world is drawn at all is a different question, and it needs no renderer:
`ackee_engine::render::is_headless(world)` reads a marker that `insert_renderer` puts in beside
the renderer and that stays while the renderer is busy elsewhere. Give a world its renderer with
`ackee_engine::render::insert_renderer`, not `insert_resource`.

## The render thread

In a window the frame is drawn on a thread of its own, `ackee-render`, while the main thread
simulates the next one (`[window] pipelined_rendering`, on by default; `--no-pipelined-rendering`
on the player turns it off). Each frame the main thread reads the world into a packet while the
frame before is still being drawn, takes the renderer's drawing half back from that draw, and
hands both to the render thread, which records, submits and presents while the next frame's
systems run. The drawing half travels with
the packet, so there is only ever one frame in flight: **what you see is one frame older than
the simulation** (two with frame generation), and the simulation never gets more than one frame
ahead.

Nothing changes for a system. Uploads, materials, settings and the rest of the renderer's API
work as before, because the half that stays with the world keeps them and the next packet
carries them. What only the drawing half knows — the render size and scale, dynamic
resolution's scale, whether frame generation is available, the presents so far — reads back as
the frame before the one being drawn left it: a frame staler than without the thread. A resize or
a shader reload goes to the render thread with the next packet.

Headless runs, `ackee render` captures, screenshots, parity, the editor and the tests draw on the
thread that simulates, so every picture they make is the one they always made. A windowed replay
runs pipelined too and still repeats itself: virtual geometry's pages are finished on the render
thread after each draw, where the synchronous engine finished them on the main thread.

With frame generation on, a third thread, `ackee-present`, presents both of a frame's images
while the render thread draws the next frame: the generated frame as soon as the GPU has finished
it, the real frame half the interval between generated frames after that. It goes by the GPU's own
timestamps of when each image was finished, since an image is shown no sooner than that, and the
render thread submits the next frame's work around those two copies so that neither waits behind
it on the GPU's queue (ADR 0048, *On the GPU's times*).

In a trace the render thread is a track of its own, and its scopes (`render thread`, the passes,
`acquire`, `render submit`, `present`) are filed under the frame they drew, which the main
thread has usually finished by then; so are the presenting thread's (`acquire`, `present`, a real
frame's inside `frame generation present`, and `wait for the GPU`), and the render thread's `wait
for the presenter`, where its own submit waited for a copy. The main thread's `wait for the render
thread` is how long
it waited for the draw before; where that is most of the frame, the render thread is the
bottleneck, and where it is nothing, the simulation is.

### Recording on the workers

The render thread does not record the frame alone. The render graph's passes fall into
**recording groups** — setup (skinning, cloth, the GPU cull, hair, virtual geometry, the light
cull), the shadow views, the ray scene's builds, GI and fog, the pre-pass, the forward pass and
its ink, what comes before the upscaler, and the output after it — and each group records into a
command encoder of its own and finishes it on the worker pool, the render thread taking groups
as well. wgpu validates the commands and writes them for the GPU when an encoder finishes, so
that is most of what moves off the render thread. The upscaler, frame generation and the UI
record on the render thread, in order, after the pool's groups.

The command buffers go to the GPU in the order the groups were declared, in one submit, so the
GPU runs the same commands in the same order however many threads recorded them. With
`ACKEE_THREADS=1` the groups record one after another on the render thread, and every picture is
byte-identical to the one the default thread count makes. An upscaler or a frame generator that
submits the encoder it is handed (DLSS's) has everything before it submitted first, and it and
the rest of the frame record into one encoder on the render thread, as the whole frame once did.

Two walks over the scene go to the pool the same way: the shadow views' caster lists, a view a
task, and extraction's walk over the static meshes (where each stands, its level of detail and
whether the rooms keep it). Both use `tasks::par_chunks_here`, where the calling thread works
through the chunks itself and free workers help, so a pool busy with the simulation's systems
never holds the frame up; the results come back in order, and the rooms' memory of where each
mesh stands is written back on the main thread, so both walks decide what one thread would.

In a trace each group is a scope named `record <group>` (`record shadows`, `record forward`, …)
on whichever thread recorded it, with its passes and `finish encoder` inside, filed under the
frame being drawn like the render thread's own scopes.

## Walking a query in parallel

```rust
world.query::<&mut Animator>().par_for_each(128, |chunk| {
    for animator in chunk {
        animator.advance(dt);
    }
});
```

A chunk never spans two archetypes, and `par_map` returns results **in chunk order**, never
completion order — so anything built from a parallel walk is what a serial walk would have
built. Take per-element seeds from `chunk.offset()` rather than a running counter, or two thread
counts will diverge.

## Gameplay components

A component type can opt its ticks into running on several threads at once:

```rust
#[derive(Component, Default)]
#[component(parallel)]
struct Mover { speed: f32 }
```

```cpp
ACKEE_REGISTER(Mover, ackee::parallel);
```

The engine then ticks the type's entities in row chunks across the workers. **This is a promise
you are making, and nothing can check it for you:** the callbacks may touch their own entity and
their own fields and queue engine requests, and nothing else. No `static`, no global, no other
entity's components.

Inside a parallel tick the engine API is refused by default — a call that has not been audited
as safe returns its default and is logged once for the type. If you see

```text
WARN a parallel component reached for something a parallel tick may not do
```

then either the work belongs in a request, or the type should not be `parallel`.

`on_begin_play` always runs on the main thread, because constructing an instance can change the
world's shape. Graph components are always serial.

A module's [systems](data-and-systems.md#parallel-and-main-thread-systems) join the schedule with
their declarations, as the engine's own do, and run beside whatever they cannot collide with.

## Physics, cooking and baking

Physics solves its islands on the engine's workers. It is bit-stable: the world hash after 3,600
ticks is the same on one thread and on eight, so `[physics] deterministic` does not need to force
anything. What it is worth depends on the scene — rapier splits *within* an island, so one large
pile gains and many tiny ones do not. See [perf.md](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md).

`ackee cook` cooks files on the pool and writes them into the pack in the order the file list
gives, so a pack is byte-identical however many threads cooked it. Light baking shares the same
pool rather than starting its own.

## Profiling

Each worker is named `ackee-worker-N` and appears as its own track in Chrome traces and as its
own table in the editor's Profiler tab. See [Profiling](profiling.md).

## Further reading

[ADR 0034](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0034-parallel-schedule.md)
records why the design is what it is — in particular why change ticks are assigned before a
stage starts, and why a parallel tick refuses by default.
