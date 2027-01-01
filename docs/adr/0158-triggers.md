# ADR 0158: Triggers

- **Status:** Accepted
- **Date:** 2026-12-31
- **Builds on:** [ADR 0156](0156-rules.md) (rules), [ADR 0157](0157-engine-components-as-data.md)
  (engine components as query data), Phase 66's observers (ABI 1.47)

## Context

A module system ran every time its stage did. Work that answers something (a landing, a client
leaving, a component that changed) either polled every frame or went through a behaviour, whose
callbacks are per entity and run on the main thread. Observers exist, but they call a
behaviour's function, and their events carry nothing.

## Decision

**A system has at most one trigger.** `AckeeSystemInfo` grows by a kind and a subject: every
run (the default, and what an older module's shorter entry reads as), on event, on changed, on
added, on removed. A triggered system keeps its stage, its order and its layer. When its turn
comes it asks its trigger, and returns at once if nothing fired. So what runs beside what
never depends on what happened, and a run stays the same at any thread count.

**An event log in the world.** A system runs once a stage, so it has to look back. The world
keeps a log of the events and removals some system watches, with sequence numbers, and each system
remembers the last it saw. Names nobody watches are not logged. Records live for two frames
*and* two fixed steps: with frames alone, a fast display would drop an event before the next
fixed step read it. Since a paused game runs no fixed steps, the log is also limited to
65,536 records.

**Added and changed come from change ticks.** Their trigger is a query of only that filter, which
is part of the system's declared access. They count from the system's own last run, as the
filters of its queries do, and not from the last time the schedule asked it: otherwise a system
triggered by an event would miss changes made while it was not running.

**Events carry plain data.** `event_send` copies up to 4096 bytes. A system beside others queues
it with its commands, which keeps the order serial. The reader says what type it expects, and the
size is checked. A registry of event types would catch more mistakes, but would make raising an
event a declaration in two places.

**The engine's events go through the same log** under `physics.`, `net.` and `replicated.`, each
with a C struct for its data. They match what behaviours already hear.

**Names.** The plan called the sending call `event_emit`. That name has belonged to a component's
declared events since ABI 1.4, so this one is `event_send`, and nothing existing changed.

## Consequences

- A system that answers something costs a lookup until it happens.
- ADR 0157's `Removed<T>` filter is `on_removed`, with the entities in `Events`.
- Refused at load: a trigger on an unknown component, and a trigger on a `predicted` system, whose
  past ticks no longer have their events.
- A behaviour's own writes to its properties are not tracked, so `on_changed` takes data and
  engine components only.
