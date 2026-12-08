# ADR 0083: Behaviour trees over the graph VM, blackboards as components, perception in the step

- **Status:** Accepted (Phase 45)
- **Date:** 2026-10-08

## Context

Every game wrote its own AI decision code, and a game with seven kinds of creature writes it
seven times. The graph VM already had latent nodes (36c), a debugger and an animation graph
kind. Phase 45 asked for a behaviour graph kind (45a), blackboards every language reads and
writes (45b), perception (45c), environment queries (45d), and an ABI with both SDKs and a
sample (45e), deterministic on the fixed step and the same at any thread count.

## Decision

### A tree is data in a graph asset; its leaves are the VM's

`GraphKind::Behaviour` (`*.behaviour.ron`) is a graph asset with a `tree` and functions, and no
event graphs or variables (state belongs in the blackboard). The tree is composites (selector,
sequence, parallel), decorators (condition, cooldown, loop, time limit, blackboard observers)
and tasks: a function of the asset, a wait, a **latent engine function**, or an **external**
task gameplay code finishes. The tree is interpreted by `ackee_graph::behaviour::TreeRunner`, not
compiled to bytecode: a tree is a few dozen nodes ticked once a step, its interesting state is
which node runs, and keeping it as data is what lets the debugger light the running branch
without mapping bytecode back to nodes. Its functions are compiled by the ordinary compiler.

The runner reaches the world through a `TreeHost`, so it is tested without an engine. Its
state is keyed by node id in ordered maps and its only clock is the step it is ticked with.

### The tree's code runs as a component graph's does

A behaviour tree is an engine asset like an animation graph, but unlike one it must call engine
functions (a condition reads the blackboard, a task moves the agent). Rather than give it a host
of its own, `ScriptHost::with_graph_host` runs graph code for an entity outside any component,
with the same natives, components and libraries a component graph has. Latent tasks call the
latent natives' start and poll halves (36c) directly; they gained hidden **cancel** halves
(`move_to#cancel`, `play_montage#cancel`) so an abort stops the work rather than abandoning it.
An aborted task's `completed` function is not run.

### Blackboards are components; replication is the scene's key order

A `Blackboard` is a component of typed keys, read and written directly, with no queue, so a key
a C++ component writes is what a Rust component and the tree read later in the same step. A
key keeps its type for life. Keys flagged `replicated` go to clients as one array per type in
name order; both ends know the order from the scene, so names never cross the wire, and entity
keys are carried as entity references.

### Perception is a fixed-step system, parallel only where it is pure

Sight pairs (agent, target) are laid out in entity order and their rays cast with
`tasks::par_map`, whose results come back in that order; everything else is a serial walk. A
positional sound is a noise as loud as it carries (`max_distance × volume`), from no one;
gameplay reports noises with an instigator, and damage. Memory is per source; the most aware
source goes to `target_key` and where it was sensed to `location_key`.

Perception runs after the scripts and before the tick's physics step, and the trees after it
and before the animation, so a montage a task starts plays this step. Ordering it after the
physics instead would close a loop (the animation and the ragdolls feed the physics). The rays
search the world the last step built, so before the first step nothing is seen, and a collider
made since the last step (a wall gameplay spawned, a streamed piece) is asked separately:
`Physics::pending_colliders` lists them, exactly for primitives and anything a sync has built,
by bounds for a mesh or height field not built yet, and a sight line through one is blocked
(amended 2026-10-10, after the audit found a new wall seen through on its first tick).

### Queries scale and rank, and ties keep generation order

An environment query's tests filter and score points; scores are scaled to 0..1 across the
surviving points, and values that differ only by rounding count as equal so rounding is never
stretched into a ranking. Equal scores keep the order the generator made them in.

## Consequences

- The hound sample's creature plays the same in Rust and C++: its decisions are one graph.
- The hound is not a port of a Fogbound creature, as Phase 45e planned. Fogbound is in a
  repository of its own, paused, and its creatures' code was never brought over; the hound was
  written for the engine to show the same parts (patrol, investigate, chase, bite) and is
  recorded as a deviation in the roadmap (2026-10-10).
- Clients run no trees and perceive nothing; they see the server's decisions through
  replicated keys and the agent's replicated transform.
- A latent native without a cancel half is simply no longer polled when aborted; a native
  whose work outlives its polls should add one.
- Not in this phase: crowds and reciprocal avoidance (Phase 27's "its own milestone", built in
  Phase 67, [ADR 0102](0102-crowds-step-as-data.md)); a canvas for trees (the panel edits and lights them as a list).

## Addendum: deeper trees and state graphs (Phase 87, 2026-10-26)

[ADR 0107](0107-game-rules.md) records the decisions; for this ADR's parts:

- **Services.** A `service(function, every)` decorator runs the function as its node is
  entered and then on its schedule (in seconds of fixed steps, counted by the runner's clock)
  while the node runs, before the node's own work, in decorator order; it stops with the node.
  `TreeHost` gained `service`.
- **Abilities as tasks.** `task(ability(path))` activates one of the agent's abilities and runs
  until that activation ends; an abort cancels it.
- **The canvas** this ADR left out is built: `behaviour_tree::tree_layout` lays a tree out
  (leaves in file order, a parent centred over its children, a row a level) and the panel draws
  it with the running branch lit and selects a node by clicking it.
- **Perception** gained the touch sense (contacts after the last physics step and reported
  touches) and the team sense (what teammates within a radius sensed themselves this step).
  `Sense` is ordered `Team < Hearing < Sight < Touch < Damage`; the old three keep their order.
- **Environment queries** gained `donut`, `cone`, `line` and `path` generators, at most 4,096
  points each.
- **State graphs** are a second interpreted graph kind beside trees, on the same VM, script host
  and debugger reads: `GraphKind::StateMachine`, `ackee_graph::state_graph::StateRunner`.
