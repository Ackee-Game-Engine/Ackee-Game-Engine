# ADR 0034: Systems declare what they touch, and stages run the ones that cannot see each other

- **Status:** Accepted; extended by [ADR 0151](0151-data-and-systems.md) (Phase 26: gameplay modules register systems that declare their access too)
- **Date:** 2026-09-17

## Context
[ADR 0008](0008-schedule-and-fixed-update.md) built the staged schedule on an explicit constraint: *the engine is single-threaded, and will stay so until the multi-threaded scheduler on the roadmap*. This is that scheduler.

A system was `Box<dyn FnMut(&mut World)>` with a label and `before` / `after` names. It said nothing about what it read or wrote, so the schedule could not know whether two of them could run at the same time, and had to assume every pair could see every other.

The constraint that shaped everything here is the one ADR 0008 also names: **existing games, replays and C++/Rust parity reports must not change.** Concurrency that alters a single frame is worse than no concurrency.

## Decision

### A system says what it touches, or it runs alone
`SystemAccess` names the components a system reads and writes, the resources it reads and writes, and whether it queues commands. A system built with `system()` declares nothing, is treated as exclusive, and behaves exactly as it always has — so the tree kept working while this landed, one system at a time.

A system that declares gets a `SystemWorld` instead of `&mut World`: typed queries, the resources it named, and its own command queue. **Debug builds check every query and resource fetch against the declaration** and panic with the system's label; release builds take the declaration at its word. That asymmetry is deliberate — the check costs something per access, and CI runs the tests in debug.

### Two orders, and the serial one is what the stage means
- The **serial order** comes from `before` / `after` alone. It is the order commands merge in, the order change ticks are handed out in, and what `ACKEE_THREADS=1` runs.
- **Layers** come from that order plus the declarations: walking the serial order, each system lands in the first layer after everything earlier that it must follow or could see. Two systems in one layer therefore provably cannot observe each other.

Conflict edges are taken **along the serial order**, not insertion order. The roadmap said insertion order; that is right only while every system is exclusive. With `c.before(a)` and `a` inserted first — a pattern already in the tree — an insertion-order conflict edge `a → c` contradicts the explicit `c → a` and the sort finds a cycle.

### What makes a parallel run indistinguishable from a serial one
- **Change ticks are assigned before the stage starts**, in serial order. Taken as systems happened to finish, `Changed<T>` would depend on timing and replays would drift. This is the single most important rule here.
- **Commands merge in serial order**, not completion order — flushed before any exclusive system that follows them, so an exclusive system still sees everything queued before it, and again at the end of the stage. Two systems that do not conflict in *component* access can still queue commands whose order matters: both spawning changes entity ids.
- **A split query is cut at fixed boundaries** and its results collected per chunk and concatenated, so anything built from a parallel walk is what the serial walk would have built.

### One thread means no pool
Below two threads there is no pool at all: every entry point in `ackee_core::tasks` runs its work inline on the caller. `ACKEE_THREADS=1` is therefore not "the parallel engine with one worker" but the single-threaded engine — same thread, same thread-locals, same order — which is what makes it a usable reference. `tasks::install` is the exception: it always enters a pool, because a library that calls rayon itself (rapier) would otherwise reach rayon's global pool and use every core.

### Gameplay opts in per type
A component type flagged `ACKEE_COMPONENT_PARALLEL` (ABI 1.9) has its ticks run in row chunks across the workers. Inside such a tick **the engine API is refused by default**: only calls audited as parallel-safe go through, and anything else returns its default and is logged once for the type. Refusing by default is the only safe direction — an unaudited call could reach another entity, and a data race is a worse outcome than a feature that does not work in a parallel tick.

## Consequences
- The simulation benchmark (`examples/many_entities.rs`) goes from 21.98 ms to 3.69 ms a frame on eleven threads, against the 2.5× the phase asked for. See [perf.md](../perf.md).
- `scripts/ci-local.sh parity` runs every sample twice, once at `ACKEE_THREADS=1`, and compares every report and screenshot byte for byte. A frame that differs because of how many cores were available is a failure, not a tolerance.
- `World` is `Sync`. Resources live in a cell that a declared writer can reach through a shared borrow; non-`Send` resources live behind a wrapper that records the thread that made the world and panics from any other, rather than racing.
- Declarations make some existing `before` / `after` edges provably redundant — where the two systems share nothing, the order between them is not observable. `net input` lost its `.after(INTERPOLATION)` for that reason. Each such removal needs the argument made explicitly; there is no blanket rule.
- Declaring a system is not always enough to gain concurrency. Several pairs the roadmap expected cannot run together because an exclusive system sits between them, or because they share a resource. `crates/ackee_engine/tests/schedule_layers.rs` records which pairs form and which cannot, so either changing fails loudly.

## Alternatives considered
- **Inferring access from the system's body.** Not possible for C++ gameplay, and fragile for Rust. Declaration is checkable, which inference is not.
- **Allowing a parallel tick everything except a blocklist.** Rejected: the failure mode is a data race in gameplay code that nobody wrote a test for.
- **Resolving replication's component reads into the access when the stage sorts.** Rejected for `net send`: a module hot-reload changes what the registry contains, and the access is resolved once, so a reload would silently widen what the system reads past what it declared.
