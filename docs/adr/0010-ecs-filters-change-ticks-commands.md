# ADR 0010: Query filters, change ticks, command queues and non-Send resources

- **Status:** Accepted (change ticks and command queues extended by [ADR 0034](0034-parallel-schedule.md): a stage assigns every system its `this_run` tick before it starts, in serial order, and each parallel system fills its own command queue, merged in that same order)
- **Date:** 2026-09-13

## Context
The custom ECS (ADR 0002) had typed queries over archetypes and `Send + Sync` resources, and nothing else. Later phases need more:
- **Replication** has to find what changed.
- **Systems** have to select entities by components they don't read, and to defer spawns and despawns out of queries. Before this, engine code collected entity lists by hand.
- **The web build** has to keep GPU and audio handles, which are not `Send` on wasm, in the world.

## Decision
- **Filters.**
  - `QueryFilter` is a separate trait with `With<T>`, `Without<T>`, `Added<T>`, `Changed<T>` and tuples (all must match).
  - They are used through `World::query_filtered` / `query_ref_filtered`.
  - `With` and `Without` act per archetype; `Added` and `Changed` per row.
  - Plain `query` / `query_ref` are unchanged.
- **Change ticks.**
  - Every column stores `ComponentTicks { added, changed }` per row, as `u64` so it never wraps.
  - The ticks live inside `BlobVec` next to the values, so every push, swap-remove and archetype move keeps them in step without extra bookkeeping.
  - They are `UnsafeCell`s, so a mutable query can stamp a row through its shared view of the archetypes (Miri with strict provenance checks this).
- **What counts as a change.**
  - Taking `&mut T` in a query, `World::get_mut` / `get_mut_by_id`, and inserting over an existing value.
  - Marking is eager: taking `&mut T` counts even if nothing is written. That is the simplest sound choice; a `Mut<T>` wrapper can refine it later.
- **Change tick counter.**
  - The world keeps a counter and a "last change tick".
  - Filters report changes after the last change tick; mutations are stamped with the current tick.
  - A schedule sets the last change tick to each system's previous run, then advances the counter (ADR 0008). A system therefore sees changes made since it last ran, but not its own.
  - Code without a schedule can call `clear_trackers`.
- **Command queues.**
  - `CommandQueue` records boxed `FnOnce(&mut World)` changes, with helpers for spawn, despawn, insert and remove, applied in order.
  - The world owns one queue (`World::commands`), which schedules apply at the end of every stage.
- **Non-Send resources.**
  - A second resource map for types that aren't `Send`: `insert_non_send`, `non_send`, `non_send_mut`, `non_send_scope`.
  - The world is consequently not `Send`, which matches how it is used: one world per thread.

## Consequences
- **Good:** replication, editor sync and gameplay systems can ask "what changed?" instead of diffing.
- **Good:** deferred structural changes have one mechanism, and wgpu can live in the world on wasm without `fragile-send-sync-non-atomic-wasm`.
- **Cost:** 16 bytes per component per entity for ticks.
- **Cost:** eager marking over-reports for code that takes `&mut` without writing.
- **Cost:** moving a `World` to another thread no longer compiles.
