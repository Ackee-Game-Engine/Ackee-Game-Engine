# ADR 0164: Lanes and traffic

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0162](0162-large-editable-worlds.md) (roads and junctions), [ADR 0156](0156-rules.md) (rules by name), [ADR 0157](0157-engine-components-as-data.md) (engine data)

## Context

A game could build roads and nothing could use them. Crowds walk over open ground and avoid each
other; cars keep to lanes, queue, take turns and follow a timetable. A game that wants a street to
look lived in, a bus to come or an opponent to keep to the track needs the same few things.

## Decision

**A lane is a one-way line with a width, a speed and the kinds that may use it.** Kinds are bits
with the game's own meaning. Roads, rails, canals and corridors are all lanes, and the engine has
no list of what drives on them.

**Lanes can come from roads, and do not have to.** `lanes_from_road` lays them along a road of
`road_build`, `lanes_join` connects them over a junction, and both go when it goes. `lane_add` and
`lane_connect` take points and need no road.

**A driver is an entity with data.** Its place, speed, goal and habits are the `TrafficDriver` term,
which systems read and write, so a game that wants an ambulance to hurry writes to it. The
rule `traffic` moves the entities each fixed step and can be switched off or replaced.

**Cars decide from what they see ahead**: the Intelligent Driver Model for speed, turns given in order
of priority, time waited and arrival where ways cross, and lane changes when the lane beside them
is better or on their way. A way over a junction is free again once the car on it is past where
the two meet, and a car whose light closes ahead of it gives its turn back while it can still stop.

**A closed lane is all a light is.** `lane_set_open` closes a lane to those not yet on it. Phases,
barriers, and works are the game's to time.

**Routes are found when they are asked for.** The plan had a request and an answer some frames later.
A route over a city's lanes takes less than a frame's slack, and a call that answers is simpler to use.
Drivers sent off all at once find theirs over several steps.

**Vehicles near a camera are driven by the physics.** With `traffic_set_physics`, a driver that is a
vehicle steers and brakes along its lane as a player would. It bumps, rolls and can be hit. Further
away it is set on its lane, which costs a small part as much. What it does on its way is decided by
the same rules either way.

**Lanes are part of the scene file**, as `lanes`, with a driver's place under its entity's `traffic`.
The plan had a lane asset of its own, but lanes change as the game is played, and two places to
keep them would have to agree.

## Consequences

- Seventeen calls are added to the table, and nothing in it changes. They are not for graphs.
- The step is the same on every run and every machine: cars are taken in their entities' order, and the
  report a run writes has a hash of them. A world without drivers writes the report it always did.
- Ten thousand drivers cost 0.74 ms a step on one thread ([perf.md](../perf.md)), so it is not spread
  over several.
- On a network client the rule stands still; replicate the drivers' entities.
- Which cars the physics drives depends on where the cameras are, so games that need two machines to
  agree should leave `traffic_set_physics` at 0 or have one of them decide.
- Drivers see other drivers and vehicles on their lane, not people or things lying on the road. Close
  the lane, or write to the driver.
