# ADR 0102: Crowds are agents in one crate, stepped in parallel from the start of the step and applied in order

- **Status:** Accepted (Phase 67)
- **Date:** 2026-10-10

## Context

Phase 27 left crowds "as their own milestone once a game has one". Phase 67 asked for the
following.

- **Agents as data.** Crowd agents as Phase 26 data components, updated by systems in parallel,
  with bands of detail by distance chosen deterministically.
- **Steering.** ORCA for local avoidance, flow fields for agents sharing a goal, and path sharing
  over the navigation mesh, deterministic for a seed. Tests: a thousand agents through a doorway,
  no overlaps beyond tolerance, identical in a replay.
- **Drawing.** Through 63b's vertex animation textures and 51g's impostors, ten thousand agents
  in budget.
- **ABI and both SDKs,** with the night market filled with a crowd of five thousand.

Phase 26 (data components and module systems) is not built.

## Decision

### One crate, plain data, no ECS

`ackee_crowd` knows nothing of the engine. A `Crowd` holds agents in slots (position, velocity,
radius, goal, band), a walkable grid and one flow field per goal cell, and `Crowd::step` advances
it. The engine's `CrowdSim` component wraps one crowd per walking `vat_crowd`, and an exclusive
fixed-step system steps it and writes the agents into the VAT members. Without Phase 26, agents
are not ECS components. The parallelism the roadmap wanted comes from inside the step instead of
from systems.

### Parallel from a snapshot, applied in order

A step works out every moving agent's new velocity on the worker pool (`par_chunks`, which
returns results in chunk order), reading only the state at the start of the step. It then
applies them one agent at a time in slot order: sliding along walls, then pushing overlapping
pairs apart, also in slot order. A velocity therefore never depends on another agent's velocity
from the same step, so the thread count cannot change anything. Neighbour lists come from a
spatial hash whose cells keep slots in order, sorted by distance and then slot.

### Flow fields stand for path sharing

Agents bound for the same goal share one Dijkstra search over the grid, with integer costs of 10
and 14 and ties broken by cell index. Each cell then points to its cheapest neighbour, and no
diagonal step may cut a corner. The navigation mesh decides which cells are walkable, sampled at
cell centres through `NavWorld::height`. This is the roadmap's "path sharing over the navmesh"
in its cheapest form. A navmesh path per agent group would also be shared, but it gives a corridor
that still needs steering, and the field already provides one.

### Bands are distances, far turns are slot numbers

The nearest active camera decides each agent's band. Far agents step only when
`(tick + slot) % far_interval == 0`, with `far_interval` times the step. The far crowd is
spread evenly across ticks, and every run takes the same turns.

### Determinism without trigonometry in the step

ORCA's half-planes and linear programs use multiplication, division and square root, which are
exact in IEEE 754, and no trigonometry. The only `atan2` is the members' facing, which is drawn
but never fed back into the step, and not hashed: a maths library may round `atan2`'s last bit
differently, and the velocity it comes from is in the agents' hash (amended 2026-10-10; this
said the facing was hashed, which it never was).

### Steering takes its whole share where a neighbour does not steer

ORCA assumes both agents of a pair take half the way out. A neighbour in the mid or far band
only pushes away from close neighbours, so a near agent meeting one takes the whole way. Agents
slow down over the last metre before their goal's circle (the slowing first written divided by
the circle's own radius and never slowed anything), and whether an agent has arrived is decided
after the pushes, so one shoved off its goal is not counted there (2026-10-10).

### The engine steps the sim in place

`step_crowds` and gameplay's calls change the `CrowdSim` where it is; taking it off the entity
and putting it back each tick told observers (Phase 66) it was removed and added and moved the
entity between archetypes (2026-10-10). A removed agent's member stops and stands, the idle clip
at its own pace, until its slot is used again; the last member of a crowd is freed outright,
which moves no other member's index. Both hashes are in the game report: the members'
(`crowds`) and the agents' (`crowd_sims`).

## Consequences

- Five thousand agents in a debug build step in tens of milliseconds, and in a release build
  still most of a frame: the night market measured on the reference machine (`docs/perf.md`,
  2026-10-10, provisional) spends 18 to 20 ms of its CPU frame in the crowd's step, so it is
  not inside a 60 fps frame yet. The drawing is not what holds it back.
- Agents walk on the plane of their crowd's entity: there is no ground following.
- Far agents are drawn as impostors where the crowd asks for it (a `lod` section, amended into
  ADR 0098 on 2026-10-10): the members' animation moves on every second or fourth baked frame
  by distance band, past a distance they are an octahedral impostor of the mesh in one pose,
  cross-faded with it, and past a cull distance not drawn; members out of view of a crowd
  without shadows are not handed to the renderer. The drawing bands are the crowd's own and set
  apart from the simulation's (`near`, `far`), which decide how often an agent thinks.
  `docs/perf.md` has ten thousand agents and the night market measured on the reference GPU.
- Once Phase 26 exists, agents can become data components without changing the step: the
  crate's state is already plain data.

## Addendum: agents as entities (2026-11-15, Phase 67a)

Phase 26 built data components and engine query terms ([ADR 0151](0151-data-and-systems.md)),
and the agents moved onto them.

- **The crate splits its state from its agents.** `ackee_crowd::Solver` is everything a crowd
  knows besides its agents (settings, ground, flow fields, step count). Its step is three calls
  over agents kept anywhere, as slots: `begin_step` (bands and flow fields), `frame` and
  `StepFrame::velocity` (one agent's velocity from the start of the step, from any thread) and
  `finish_step` (applied in slot order, pushes, arrivals). `Crowd` is a `Solver` and slots of its
  own, and its `step` is exactly those calls, so the crate's tests and determinism are unchanged.
- **The engine keeps agents as entities.** Each agent is an entity with a `CrowdAgent`
  component, `#[repr(C)]` and laid out as the ABI's `AckeeCrowdAgentData` (48 bytes, added
  before 1.52 shipped). The crowd's `CrowdSim` keeps its `Solver` and which entity holds each
  slot.
- **One step.**
  1. Gather every crowd's agents into slot order in one walk of the column; a row counts only
     where its crowd's table says its slot is that entity.
  2. Start each crowd's step.
  3. Work out every velocity by walking the column on the worker pool (`par_map`).
  4. Finish each crowd in slot order.
  5. Write the rows back in one walk on the pool.

  Velocities depend only on the state at the start of the step, and everything ordered is in
  slot order, so a crowd stepped as entities gives the same bits as a `Crowd` holding the same
  agents, at any thread count (`agents_are_entities_and_step_as_a_plain_crowd_does`, 240 ticks
  with an agent removed and one added). The report's `crowd_sims` hash is unchanged.
- **Gameplay reaches them as data.** Module systems name `"CrowdAgent"` as a query term, through
  an engine-term registry the host gained for it (`ScriptHost::add_engine_term`, which also gives
  each engine term its own size: a `Parent` handle had been read as a `Transform`'s 48 bytes).
  - What a system may write: the goal, or the position to move an agent. The crowd rewrites the
    rest every step.
  - What it may not do: spawn or insert agents with commands. The host refuses it, and so do
    both SDKs, at compile time.
  - An agent despawned by gameplay frees its slot at the next step. A crowd's agents are
    despawned with it (`release_entity`).
- **The cost.** At 10,000 walking agents, `crowd_step_bench` puts the entities' bookkeeping
  (gathering, matching rows to slots, writing back) at about 1 ms of a 25–26 ms step on the
  reference machine's default threads. The steering and the serial pushes are still the step's
  cost, as before.

