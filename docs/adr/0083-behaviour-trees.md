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

### Queries scale and rank, and ties keep generation order

An environment query's tests filter and score points; scores are scaled to 0..1 across the
surviving points, and values that differ only by rounding count as equal so rounding is never
stretched into a ranking. Equal scores keep the order the generator made them in.

## Consequences

- The hound sample's creature plays the same in Rust and C++: its decisions are one graph.
- Clients run no trees and perceive nothing; they see the server's decisions through
  replicated keys and the agent's replicated transform.
- A latent native without a cancel half is simply no longer polled when aborted; a native
  whose work outlives its polls should add one.
- Not in this phase: crowds and reciprocal avoidance (Phase 27's "its own milestone"); a canvas
  for trees (the panel edits and lights them as a list).
