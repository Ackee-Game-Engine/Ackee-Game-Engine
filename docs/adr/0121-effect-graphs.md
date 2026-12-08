# ADR 0121: Effects are module stacks that lower to the particle simulation

- **Status:** Accepted
- **Date:** 2026-10-27
- **Phase:** 76 ("Emitter Graph")
- **Extends:** [ADR 0079](0079-effects.md)

## Context

Main's particles are a fixed set of fields (`ParticlesDesc`). Phase 41 added curves, flipbooks,
collision, sub-emitters, trails and mesh particles, still as fields. Their motion is closed form
(gravity, drag and wind from birth state and age), and particles with curves are stepped on the
CPU. The Full tier's compute pass places and fades them; the Downlevel tier does that on the CPU.
Every parity report hashes each named emitter's particles to the bit.

VFX artists expect three things the fields do not give them:

- behaviour built from modules;
- simulation on the GPU;
- a debugger.

The phase had to add all three without moving a single existing particle. Fogbound's 123 effects,
and the samples' parity reports and screenshots, depend on that.

## Decision

### An emitter is three stacks, and its built-in modules are the old fields
An effect (`*.fx.ron`, `ackee_fx::EffectDesc`) is a list of emitters. Each emitter has a
**spawn**, an **update** and a **render** stack of `Module`s. Every `ParticlesDesc` field is
exactly one built-in module:

- `Rate`, `Burst`, `Capacity`, `Lifetime`, `Speed`, `Cone`, `Area`, ... in the spawn stack;
- `Gravity`, `Drag`, `SpeedOverLife`, `Collision`, `SubEmitter` in the update stack;
- `Size`, `ColorOverLife`, `Flipbook`, `Soft`, `Mesh`, `Trail` in the render stack.

An emitter **lowers** (`ackee_fx::lower`) by applying its modules in stack order to a default
`ParticlesDesc`; a later module of a kind replaces an earlier one. An existing description
**converts** (`from_particles`) to the core modules plus one module per non-default field.
Lowering the conversion gives back the same description bit for bit. So a converted effect is
simulated by the same code, from the same input, with the same seed: it cannot drift.
`crates/ackee_fx/tests/convert.rs` proves this for every emitter in the repository:

- the one particles file and the 23 emitters written into scenes and prefabs;
- the render tests' fixtures.

It checks the description, the simulated particles and their instances. It also renders each
emitter both ways, on both tiers, byte for byte. A `*.particles.ron` loads anywhere an effect is
named, as the one-emitter effect it converts to.

Curves may be `Linear` (Phase 41's keys) or `Smooth` (an `ackee_curve::Curve` with tangents,
Phase 81's shared type). A smooth curve is baked at lowering into 64 keys, one at each of the
simulation's curve samples, so the tables read the curve exactly there.

The stacks also add what has no field:

- custom modules;
- a grid;
- particle lights;
- a data channel.

These lower beside the description into a `LoweredEmitter`.

### CPU modules run through the graph VM on the fixed step
A CPU module is a function of a `*.graph.ron` function library. Its inputs and outputs are matched
by name:

- inputs: `position`, `velocity`, `age`, `lifetime`, `life`, `delta`, `time`, `id`, `random`;
- outputs: `velocity`, `position`, `lifetime`, `kill`.

`ackee_fx::cpu::CpuStack` runs the spawn modules once on each new particle. It runs the update
modules for each whole fixed step (1/60 s) owed, so frame times do not change what happens.
An emitter with an update module is `scripted`: its particles are stepped, not placed in closed
form.

Calls are pure per particle, so the thread split cannot change a bit. This is tested at one to
eight threads. The arithmetic is the VM's, not the game's, so a module gives the same particles
whichever language the game is written in. The fire-and-smoke sample's report hashes a
CPU-module-driven emitter in its parity row. That is why a CPU module may affect gameplay.

### GPU modules go through the material compiler
A GPU module is a material function graph (`*.matgraph.ron`):

- its Function Inputs are particle attributes (`Position`, `Velocity`, `Color`, `Age`, `Life`,
  `Size`, `Random`, `Time`);
- its Function Outputs are `Color`, `Size` and `Offset`.

`ackee_fx::gpu` does not have a compiler of its own. It places the module as a Material Function
node in a wrapper graph, whose inputs are the material inputs a particle fills, and
`ackee_material` compiles that wrapper into WGSL. The kernel fills a `GraphContext` from each
particle and calls the generated `graph_function_<n>`. naga validates the whole kernel.

The subset is the material graph's value nodes. These are refused, with the reason given:

- textures;
- anything that reads the frame (Scene Color, Depth Fade, irradiance, wetness);
- screen and view inputs.

The CPU reference is the material evaluator. Under Phase 57's rule the kernel runs through
`ackee_gpu_jobs::run` and is held to that reference within the material tests' arithmetic
tolerance (2e-4) with `--verify`. GPU modules are visual only, by construction: their outputs are
a colour, a size and an offset to the drawn position.

### Grids on the Full tier; the Downlevel tier keeps CPU particles
`ackee_fx::grid::Smoke` is a cell-centred velocity, density and temperature grid, 2D (one cell
deep) or 3D. A step:

1. adds the source;
2. applies buoyancy;
3. advects semi-Lagrangian;
4. projects with Jacobi iterations.

`grid.wgsl` has one kernel per stage, and all the steps go in one submission. `step_cpu` runs the
same stages with the same arithmetic. The tests hold the GPU's smoke column, 2D and 3D, to
reference images (PGM) written by the CPU.

Neighbour queries build a grid of cells, one radius wide, on the GPU in three passes (count,
prefix sum, scatter), then walk the 27 cells around each particle. On quantised positions they
are exact against every pair tested.

Depth-buffer collision is Phase 41c's and already runs on the Full tier. A `Grid` module lowers
on the Downlevel tier to CPU particles at `downlevel_fraction` of the count and rate.

### Data channels are effects with a channel
An effect may declare a `channel` (`ackee_fx::channels::ChannelDesc`). The scene entity that
names the effect becomes the channel's pool, and its first emitter is the one emitter every
event bursts from. Each frame, `ackee_engine::effects::drain_channels`:

1. drops events past the channel's cull distance from the active camera;
2. takes the rest nearest first, within the channel's events-a-second token bucket and its pool's
   particle cap;
3. bursts each event taken along its normal (`ParticleEmitter::emit_from`).

A thousand impacts a second stay inside the budget (tested). Gameplay writes to a channel through
`ackee_engine::effects::write_channel`. The script call is ABI 1.51's (see the needs file):
`fx_channel_write` and `fx_channel_stats` since 2026-11-07 ([ADR 0125](0125-abi-1-51.md)).

### Light from effects goes through the clustered lights
A render-stack `Light` module becomes a `ParticleLights` component. When the renderer extracts a
frame, each lit emitter gives up to `max_lights` of its particles as point lights, spread evenly
through them in birth order. Each light takes its particle's colour, and its alpha if the module
asks for that. Across all emitters, the nearest `PARTICLE_LIGHT_BUDGET` (64) to the camera are
kept. They join the frame's local lights, so they are clustered, culled and shaded like any point
light, on both tiers and both pipelines.

Lit translucent particles already took the probe and cluster light in `lit_particles.wgsl`
(Phase 41b), forward, as ADR 0069 keeps translucency forward.

### The debugger
`ackee_editor_core::effect_editor::EffectPreview` runs an effect as the engine does. Scrubbing is
exact: seeking re-simulates from the start in the fixed steps that playing takes, and built-in
motion is closed form. The preview reports, per emitter:

- live particles and capacity;
- CPU milliseconds;
- GPU module instruction estimates;
- lights.

`ackee_fx::debug::warnings` raises a warning for an emitter at its capacity and for an effect past
its `budget` (particles, lights, CPU ms). The Particles tab shows all of this for a `*.fx.ron`,
with the stacks edited a module at a time. The MCP `effects.*` tools read, edit, convert, preview
and compile.

## Consequences

- `ParticlesDesc` and the particle simulation are unchanged, so every existing parity report and
  screenshot stays byte-identical.
- An entity names an effect with `effect` (a new scene section). Its first emitter is the entity's
  own, seeded as a `particles` emitter would be. The other emitters are children named
  `<entity>/<emitter>`, so the report's particle hashes and every system that works on emitters
  covers them.
- GPU modules are compiled and validated when an effect loads, and the debugger shows their size.
  Drawing them in the renderer's particle compute pass (a pipeline per module after
  `cs_particles`) is follow-up work. The kernel and its verification are what that pass will
  run.
- The grid solver runs as a GPU job against its CPU reference. Drawing a grid's density as a
  volume in the frame is follow-up work, on Phase 53's volumetric path.
- Stacks are edited as stacks. Showing a stack as a graph on the shared canvas is follow-up work:
  the stack already has the canvas's order (spawn, update, render).

## Alternatives considered

- **A new particle simulation for module stacks.** It would make every converted effect a new
  simulation to prove equal. Lowering to the existing one makes that equality hold by
  construction.
- **A second WGSL generator for GPU modules.** Rejected: the material compiler already has the
  nodes, the CPU evaluator, the Downlevel limits and the tests.
- **CPU modules as native code.** They would not be the same in both languages unless written
  twice. The VM is one implementation.
