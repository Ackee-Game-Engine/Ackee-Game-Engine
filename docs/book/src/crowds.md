# Crowds

Phase 67 makes Phase 63's crowds walk. A `vat_crowd` section with a `walk` section turns its
members into **agents**. They spawn in a rectangle, walk to their goals, step around each other and
the walls, and are drawn as the crowd's members, playing the walk clip at their pace or the idle
clip when they stand. Thousands of them cost one draw (the VAT path) and a parallel step on the
fixed tick.

```ron
(
    name: Some("Market crowd"),
    transform: (translation: (0.0, 0.0, 0.0)),
    vat_crowd: Some((
        vat: "robots.vat.ron",
        walk: Some((
            agents: 5000,
            spawn: ((-40.0, -40.0), (40.0, 40.0)),
            area: Some(((-60.0, -60.0), (60.0, 60.0))),
            goals: [(30.0, 0.0), (-30.0, 0.0), (0.0, 30.0), (0.0, -30.0)],
            near: 30.0, far: 80.0, far_interval: 4,
            seed: 3,
        )),
    )),
),
```

Rectangles and goals are on the ground, given as x and z relative to the crowd's entity. Each
agent walks to the goal its number picks, in turn. The ground is a grid over `area`, with
`cell`-sized cells. Where the scene has a [navigation mesh](navigation.md), only the cells on the
mesh are walkable, so walls, stalls and water stop agents as they stop characters; `blocked` lists
rectangles no one walks through besides. `max_speed` (1.4 m/s), `radius` (0.3 m), `walk_clip`
(`"Walk"`) and `idle_clip` (`"Idle"`) are the agents' own.

## How they walk

**Flow fields.** Every agent heading for the same goal shares one flow field: a single search out
from the goal over the walkable grid, which tells each cell which way leads towards the goal,
round the walls. A thousand agents heading for one door cost one search rather than a thousand
paths.

**Avoidance.** Near the cameras, each agent chooses its velocity by ORCA (optimal reciprocal
collision avoidance). Each neighbour within three metres rules out the velocities that would hit
it within two seconds, on the assumption that the neighbour will turn its share too. A small
linear program then picks the allowed velocity closest to where the agent wants to go, or the
least bad one when a crush leaves none allowed. Agents slide along walls they would walk into,
and any that still overlap are pushed apart.

**Detail by distance.** The distance to the nearest active camera puts each agent in a band:

| Band | Distance | What it gets |
|---|---|---|
| Near | under `near` (30 m) | Full avoidance, every tick |
| Mid | under `far` (80 m) | Its flow field and a push away from neighbours, every tick |
| Far | beyond `far` | Its flow field, on one tick in `far_interval` (4), with that many ticks' worth of time |

Bands come from distances and far agents take turns by their numbers, so the bands are the same
in every run. A headless run, which has no camera, gives every agent full avoidance.

## From gameplay

ABI 1.48 adds agents, removes them, sends them places and reads them:

```rust
let crowd = ctx.find_entity("Market crowd").unwrap();
let at = Vec3::new(0.0, 0.0, -5.0);
if let Some(shopper) = ctx.add_crowd_agent(crowd, at, Vec3::new(20.0, 0.0, 10.0)) {
    ctx.set_crowd_agent_goal(crowd, shopper, Vec3::new(-20.0, 0.0, 10.0));
    if let Some(agent) = ctx.crowd_agent(crowd, shopper) {
        // agent.position, agent.velocity, agent.goal, agent.arrived, agent.band
    }
}
let there = ctx.crowd_arrived_count(crowd);
```

```cpp
const auto shopper = add_crowd_agent(crowd, ackee::Vec3{0.0f, 0.0f, -5.0f}, ackee::Vec3{20.0f, 0.0f, 10.0f});
if (shopper) {
    set_crowd_agent_goal(crowd, *shopper, ackee::Vec3{-20.0f, 0.0f, 10.0f});
    if (const auto agent = crowd_agent(crowd, *shopper); agent && agent->arrived) {
        remove_crowd_agent(crowd, *shopper);
    }
}
```

`add_crowd_agent` gives the new agent's id, or none for an entity that is not a walking crowd;
`crowd_agent_count`, `crowd_arrived_count` and the rest answer 0, none or false for one, and on
an engine older than 1.48 (`has_crowd_agents`). Positions and goals are relative to the crowd's
entity; their y is ignored on the way in and 0 on the way out. An agent that is removed leaves
its member standing where it was, the idle clip at its own pace; the crowd's last member goes
with its agent. A slot that is freed is reused, lowest first, and its member with it. Graphs have the
same calls under Gameplay|Crowds.

## Agents as data

Each agent is an entity of its own with a `CrowdAgent` component, so a module system can walk a
crowd's agents in bulk, as it walks its own data (see [Data and systems](data-and-systems.md)):

```rust
/// Sends every even-numbered agent to the square.
#[system(stage = fixed_update)]
fn regroup(mut agents: Query<&mut CrowdAgentData>) {
    for agent in agents.iter() {
        if agent.slot % 2 == 0 {
            agent.goal = Vec2::new(0.0, 25.0);
        }
    }
}
```

```cpp
void regroup(ackee::Query<ackee::Write<ackee::CrowdAgentData>> agents) {
    for (auto [agent] : agents) {
        if (agent.slot % 2u == 0u) {
            agent.goal = ackee::Vec2{0.0f, 25.0f};
        }
    }
}
ACKEE_SYSTEM(regroup, ackee::fixed_update);
```

The query term is `"CrowdAgent"`, laid out as the ABI's `AckeeCrowdAgentData`: the crowd's
entity, the agent's place, velocity and goal (on the crowd's ground plane, x and z relative to
the crowd's entity), its radius, its id (`slot`, what the calls above take), its band and
whether it has arrived.

- **What gameplay may write.** A new `goal`, or a new `position` to move it; the crowd's next
  step takes them.
- **What the crowd owns.** `crowd` and `slot`, which the crowd rewrites every step, along with
  `velocity`, `band` and `arrived`.
- **Making and removing agents.** Agents come and go through the calls above, never through
  `Commands`; the SDKs refuse a `CrowdAgentData` in a spawn or an insert.
- **Despawning one.** An agent entity gameplay despawns frees its slot at the next step, its
  member left standing, as `remove_crowd_agent` leaves one.
- **Removing a crowd.** Its agents go with it.

The step walks the same `CrowdAgent` column on the worker pool, each agent reading the state at
the start of the step, and gives the same bits as before agents were entities. Agents as entities
(Phase 67a, 2026-11-15) cost about 1 ms of a 10,000-agent step over the crowd keeping them in slots
of its own (see `docs/perf.md`); the steering itself is the step's cost.

## Drawing many of them

A walking crowd is drawn as any `vat_crowd` is, and takes the same `lod` section (see
[Rendering extras](rendering-extras.md#crowds-vertex-animation-textures)): members far from the
camera move on to a new baked frame every second or fourth frame of their clip, the farthest are
drawn as an impostor of the mesh, cross-faded with it, and members out of view are not drawn at
all unless the crowd casts shadows. The bands that steer agents (`near`, `far`) and the bands
that draw them are set apart: one is how often an agent thinks, the other how much of it the
camera can see.

Gameplay reads and sets a crowd's distance bands with `crowd_bands` and `set_crowd_bands`
(ABI 1.49): where members move on every second and every fourth baked frame, and past which
nobody is drawn. A crowd whose scene gave no `lod` section answers the largest float for both
bands, as it plays every frame at any distance; setting its bands gives it one, without an
impostor.

## Determinism

The new velocities are worked out for all agents at once, on the worker pool, from the state at
the start of the step. They come back in agent order and are applied one agent at a time. The
search costs are integers, ties are broken by cell and agent number, and nothing but square roots
touches the floats on the way. The same crowd stepped the same way gives the same bits at any
thread count. The members' hash is in the report under `crowds` and the agents' own (places and
velocities) under `crowd_sims`, so `ackee parity` holds a crowd to C++ and Rust; the lights
sample's night market is simulated headless in both languages by the engine's parity test.

## Steering

Near agents steer by ORCA, each taking half the way out of a neighbour's path; a neighbour in
the mid or far band does not steer that way, so a near agent takes the whole of it. Every agent
slows down over the last metre before its goal's circle, and whether it has arrived is decided
after the step's pushes.

## What is not here yet

- **Ground following.** Agents walk on the plane of their crowd's entity; a market on a slope
  needs one crowd a level.
