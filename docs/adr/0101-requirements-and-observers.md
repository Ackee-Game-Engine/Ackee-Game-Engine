# ADR 0101: Requirements are met at once, observers run at the flush, removals are told first

- **Status:** Accepted (Phase 66)
- **Date:** 2026-10-10

## Context

Phase 66 asked for two things.

- **Required components.** A component declares components it requires, and they are inserted
  with defaults when it is added, once and in a fixed order.
- **Observers.** Systems that run when a component is added, changed or removed, or when a module
  event is triggered on an entity. They must run at the command flush in the schedule's serial
  order (ADR 0034), so they never make a run depend on threads. Hook-maintained hierarchies stay
  rejected, as the roadmap has them (ADR 0009 keeps the hierarchy above the ECS). A despawn must fire remove observers before Phase 30a's cleanup.

The roadmap also tied requirements to Phase 26's data components. Phase 26 was not built yet, so
requirements applied to the components that existed: engine components and modules' behaviour
components. Data components joined on 2026-11-13 (see the last addendum).

## Decision

### Requirements live in the world and are met inside the insert

`World::require(component, required, constructor)` records a requirement, keyed by component id.
When `component` is added to an entity, by `insert`, `insert_by_id` or a spawned bundle, the
insert meets its requirements before it returns. Each one the entity lacks is inserted through its
constructor, in declaration order, which recursively meets that component's own requirements. A
requirement already met is skipped. That gives "once, in a fixed order" with no extra machinery,
and no one, whether a system, an observer or the renderer, ever sees the entity without what it
requires.

### Additions, changes and events are queued; the flush runs them

`World::observe(trigger, fn)` registers an observer. An addition or an event pushes the trigger
onto the world's pending list, and nothing runs at that moment. `World::apply_commands`, which the
schedule calls at the end of every stage after merging the per-system command queues in serial
order, applies the commands and then flushes. The flush handles each pending trigger in the order
it happened, running its observers in registration order, and repeats while observers cause more
triggers, up to 64 rounds.

Changes are not queued: change ticks already record them. The flush asks each Changed observer
which entities' components changed since it last looked, in entity order. Because the flush is
serial and its input is the serially merged commands, an observer chain is the same at any
thread count.

### Removals are told before they happen

A removal is different: once it happens, nothing is left to read. Removed observers therefore run
immediately, before the component leaves, on `World::remove` and for every component of a
despawned entity. This is still deterministic, because structural removals happen only where a
`&mut World` exists, in serial order. The engine's despawn (`release_entity`, used by both
`despawn_entity` and the script host's cleanup) calls `World::notify_despawn` first, so remove
observers see the entity whole before its materials and scene id are released. The despawn
afterwards does not tell them a second time.

### Gameplay observers are queued for the script host

A module's observer is a function of one of its components, on an entity, registered through ABI
1.47. Its ECS closure does not call into the script host, which may be borrowed at that moment.
Instead it queues the call, and the host drains the queue on the main thread in FIFO order. The
queue keeps the flush's order, and a call whose observer entity or component has gone is
dropped.

### No cost when unused

The hot paths check `World::reactive()`, which is false until something requires or observes.
A world with no requirements and no observers inserts, removes and despawns exactly as before,
and every existing replay is unchanged.

## Consequences

- An observer that loops (each round causing another trigger) is cut off after 64 rounds and
  resumes at the next flush, rather than hanging the frame.
- A gameplay Removed observer runs after the removal, when the host drains its queue. Engine
  observers, which run in the closure, see the component before it goes.
- Requirements and observers are not saved: modules declare them again when they load, as they
  do their other run-time setup.
- Phase 26's data components will meet requirements and fire observers through the same world
  calls once they exist, with no change to this design.

## Amendment (2026-10-10, the audit of Phases 36-67)

- **A Changed observer ignores its own writes.** The first flush stamped every Changed
  observer's look before any of them ran, so an observer writing the component it watches saw
  its own write in the next round and ran again, up to the 64-round limit, on every flush. Now
  each Changed observer looks, runs, has its queued commands applied, and only then is stamped,
  with the change tick advanced past it: its own writes are seen, others' are not. Observers run
  in registration order within a round, so one that runs later sees an earlier one's writes in
  the same round.
- **A Changed observer's look costs a pass over the ticks.** It reads the component's change
  ticks archetype by archetype and sorts only the entities that changed, where it used to
  collect and sort every entity holding the component.
- **`notify_despawn` lasts until the next flush.** The despawn it announces has to come before
  the flush; one that never comes is forgotten there, so a later removal from the still-living
  entity runs its Removed observers as usual.
- **Gameplay's requirements end with the modules.** `ScriptHost::unload_all` ends every
  requirement made through `component_require`, as it ends observers, since a required module
  component could no longer be made.
- **The SDK and ABI comments said removals were seen "while the component is still there".**
  That holds for engine observers only. A gameplay observer's call is queued to the host's next
  update, after the component or the entity has gone, as the Consequences above say; the
  comments now say so.
- **Requirements are still declared by a runtime call.** The plan wanted them in the module
  descriptor (an extension table); that is an ABI change left for a later minor.

## Addendum: requirements declared in the module (ABI 1.49, 2026-10-11)

The extension table the plan named is built. `AckeeComponentExt` gains `requirement_count`,
`requirement_size` and `requirements`, an array of `AckeeRequirementInfo` (the required
component's name, as `component_require` takes one), read only from a 1.49 module whose entries
reach the fields: a 1.9 to 1.48 module's entries are 88 bytes, the last four padding where
`requirement_count` now is. The host resolves a module's declarations once it has registered the
module's components -- the declaring module's own type first, then as `component_require`
resolves names -- and keeps a name nothing has yet pending, trying it again after every later
load and reload, so two modules can require each other's components in either load order. Each
declaration is kept with its module: unloading ends them (`World::unrequire`, leaving a pair
gameplay also asked for at run time), and a hot reload ends the module's and reads them again.
The SDKs declare them beside the type: `#[require(Other, "Transform")]` in Rust and
`ACKEE_REQUIRE(Type, "Other")` in C++; a component graph lists them as `requires`. The run-time
`component_require` stays.

## Addendum: data components (2026-11-13, after Phase 26)

Phase 26 built data components ([ADR 0151](0151-data-and-systems.md)): plain data in the ECS's
own columns, inserted by id. Its by-id inserts and spawns already met requirements and fired
observers like any other insert. Only the host's names did not reach them: `component_require`,
declared requirements and `observer_add` resolved behaviours and engine components, so a data
component's name was refused as unknown. The host now resolves data types too, after a qualified
behaviour name and before the engine's names, short names included. A required data component is
inserted with its type's defaults, read when the requirement runs from a world resource the host
keeps current (`DataDefaults`). A requirement made before a hot reload therefore inserts the new
layout's defaults. One whose type has gone, or whose layout does not match the world's, inserts
nothing and is logged. A data component declares no requirements of its own in its module
(`AckeeDataInfo` has no requirement table), so its requirements are made with
`component_require`. Tests: `data_components_require_and_are_required`,
`observers_watch_data_components` and the reload test in
`ackee_script_host/tests/data_systems.rs`, in Rust and C++.
