# ADR 0151: Data components, module systems and module resources (ABI 1.52)

- **Status:** Accepted
- **Date:** 2026-11-13 (built 2026-11-12 and 11-13 on `phase-26-data-and-systems`)
- **Phase:** 26, "Data and Systems"
- **Builds on:** [ADR 0002](0002-custom-ecs.md), [ADR 0004](0004-script-object-model.md),
  [ADR 0010](0010-ecs-filters-change-ticks-commands.md), [ADR 0011](0011-abi-extension-tables.md),
  [ADR 0012](0012-reflection-v2.md), [ADR 0021](0021-replication-schema.md),
  [ADR 0034](0034-parallel-schedule.md), [ADR 0125](0125-abi-1-51.md)

## Context

Every script type was a **behaviour**: a heap object behind a `ScriptSlot`, ticked once per
entity, reaching other entities one call at a time (ADR 0004). That is what keeps C++ classes
with vtables and `std::string` members safe, and it is also why gameplay could never walk packed
data. The script API had no query, no way to register a system, no run-time component insert or
remove, and no change filters, command queues or resources. A game that wanted ten thousand
agents had to write Rust against `ackee_engine` directly and give up C++, hot reload,
play-in-editor and packaging.

## Decision

A module can declare, beside its behaviours, **data components**, **module resources** and
**systems**. All three arrive in ABI **1.52**, one minor, `ACKEE_DATA_SYSTEMS_MINOR = 52`.

### The ABI

- `AckeeModuleExt` grows from 64 to 112 bytes (`ACKEE_MODULE_EXT_1_51_SIZE = 64`): a table of
  data types, one of systems and one of resources, each a count, an element size and a pointer,
  so each table can grow by appending as ADR 0011's tables do. Resources reuse `AckeeDataInfo`.
- `AckeeApi` gains eleven calls from `ACKEE_API_1_51_SIZE` (4,600 bytes):
  `system_query_next`, `system_mark_changed`, `system_resource`, `data_handle`,
  `resource_handle`, `data_get`, `resource_get`, `command_spawn`, `command_insert`,
  `command_remove` and `command_despawn`. Every one is refused outside the context it belongs
  to (a system's `run`, or a behaviour's tick for the handles and `data_get`).
- New structs: `AckeeDataInfo` (a type description with reflected fields and flags),
  `AckeeTermInfo`, `AckeeQueryInfo`, `AckeeResourceAccess`, `AckeeSystemInfo` (80 bytes),
  `AckeeSystemContext`, `AckeeChunk` and `AckeeTransformData` (48 bytes: translation at 0,
  rotation at 16, scale at 32).
- Constants: `ACKEE_STAGE_PRE_UPDATE`, `_FIXED_UPDATE`, `_UPDATE`, `_POST_UPDATE`; term accesses
  `ACKEE_TERM_READ`, `_WRITE`, `_WITH`, `_WITHOUT`, `_ADDED`, `_CHANGED` and
  `_WRITE_MARKED` (0 to 6); system flags `ACKEE_SYSTEM_PARALLEL`, `_MAIN_THREAD`, `_COMMANDS`,
  `_PREDICTED`; `ACKEE_DATA_REPLICATED` for a resource.

A module built against 1.51 or earlier leaves the new tables absent (its extension is shorter)
and never reaches past the table it knew. `probe_abi_1_51` is the frozen proof, beside the
probes of every earlier minor.

### Data components live in the ECS's columns

A data type is registered as a foreign `ComponentDescriptor` named `module.Type`, with **no drop
function**: every value lives in its archetype's `BlobVec` column and moves by byte copy. What
makes that sound is enforced at registration: fields are numbers, vectors, quaternions,
matrices, colours, enums, `AckeeEntity`, and fixed-size arrays and nested structs of those. A
string, an asset path or a dynamic array is refused, with the field named. Text belongs in a behaviour or in
the scene.

The host keeps its own registry of data and resource types beside its behaviour types. When a
module unloads or a type disappears in a reload, the type is retired but its component id is
kept, so a scene naming it keeps the data for when it returns (as behaviours' do).

### Engine components in queries

`Transform` becomes `#[repr(C)]` with its layout asserted, and mirrors `AckeeTransformData` byte
for byte; `GlobalTransform` and `Parent` become `repr(transparent)`, and `ackee_ecs::Entity` is
`repr(C)`. A query may write `Transform` and read `GlobalTransform` and `Parent`; parenting
stays with the hierarchy calls. Considered: copying transforms in and out of a query. Rejected:
it doubles the cost the phase exists to remove, and the layout assertions make the shared
layout as safe as a copy.

### Dynamic queries and re-layout in `ackee_ecs`

`DynamicQuery` is built at run time from component ids with an access per term and yields
`DynamicChunk`s: an entity slice and one raw column pointer per fetched term, with the rows'
change ticks. It caches its matched archetypes keyed by the archetype count (archetypes are only
added), and `World` gained a component-to-archetypes index (`archetypes_with`, `count_with`).
`relayout_component` moves every column of an id into a new layout through a migration
function, keeping the id, the entities and their ticks; dynamic resources have the same.
`benches/iteration.rs` is the baseline: the dynamic walk runs at the typed walk's speed (0.28 ms
against 0.30 ms per 100,000 entities). The tests in `tests/dynamic.rs` are clean under Miri.

### Systems join the engine's schedule

The host turns each declaration into a `SystemAccess` and publishes the module's systems as
`ExternalSystems`, a world resource the engine's `Schedule` syncs at each stage. Module systems
join the same layers as the engine's and run beside anything they provably cannot see. A system
nothing orders runs after the stage's behaviours (`scripts` or `scripts fixed`), and is placed
straight after that entry, before physics. The schedule publishes its own labels before modules
load, so a system ordered against a label no stage has is refused at load, naming the system;
so is a term that names no data component, a resource nothing declares, a system both
parallel and main-thread, a predicted system outside `FixedUpdate`, two queries that reach a
component one of them writes, and a parallel system that writes a resource.

How a system walks its rows:

- **Ordinary systems** walk whole chunks.
- **Parallel systems** split their first query into pieces of 1,024 rows, run the pieces on the
  task pool, and merge the pieces' commands in piece order. Spawned ids therefore do not depend
  on the thread count.
- **Main-thread systems** walk with a cursor that looks the world up again on each call, so
  they may call anything a behaviour may.

A `Write<T>` term stamps every row it visits. `ACKEE_TERM_WRITE_MARKED` (`Marked<T>` in both
SDKs, whose rows are a `Mut<T>`) stamps only the rows the system marks with
`system_mark_changed`, so `Changed<T>` stays exact for a system that writes conditionally. The
SDKs mark a row the first time it is written through. An `alive` flag stops a stale body from running after a
reload.

### Commands and module resources

Each system queues spawns, inserts, removes and despawns through the API. A spawned entity is a
placeholder (generation 0, top index bit set) until the queue is applied in the stage's serial
order. Placeholders are then remapped, including any held in entity fields of the values queued
alongside.

Module resources are ECS dynamic resources keyed by `DynamicResourceId`, with reads and writes
in `Access`. They are reflected in the editor and MCP, saved with the game, set per scene through
a new `resources` map in the scene file, and replicated as a whole when declared so
(`#[resource(replicated)]`, `ACKEE_RESOURCE_REPLICATED`).

### Hot reload, saves, networking

- **Hot reload.** A reload ends the module's systems, re-reads its tables and migrates every
  data component and resource whose layout changed, by field name and type, through the ECS's
  re-layout. A new field takes its default, a removed or retyped one is dropped, and both are
  logged. `tests/data_reload.rs` changes a layout under a running game.
- **Saves.** A save records each entity's current data components and every module resource.
- **Networking.** Replicated data fields join the replication schema and its hash, as
  behaviours' properties do. A `FixedUpdate` system flagged `predicted` re-runs during a
  client's re-simulation over the predicted entities only, one row at a time, beside
  `fixed_update_entities`. `tests/net_data.rs` shows the reconciliation failing without it.

### The SDKs

- **Rust.** `#[derive(Data)]` and `#[derive(Resource)]` (compile errors for anything not `Copy`
  and `#[repr(C)]`). `#[system(stage = …, before = "…", after = "…", parallel, main_thread,
  predicted)]` over plain functions whose parameters generate the declaration: `Query<D, F>`,
  `Res`, `ResMut`, `Commands` and `&SystemCtx`, with `D` built from `&T`, `&mut T`, `Entity`,
  `Marked<T>` and tuples, and `F` from `With`, `Without`, `Added` and `Changed`. The macro
  rejects aliasing `&mut` terms and a resource reached twice where one access writes it.
  `ackee::module!` gains `data:`, `resources:` and `systems:`. Behaviours reach data through
  `ctx.get`, `get_mut`, `insert`, `remove` and `spawn_data`.
- **C++.** C++20 and newer. `ACKEE_DATA` and `ACKEE_RESOURCE` (with
  `static_assert(std::is_trivially_copyable_v<T>)` and a standard-layout check) and
  `ACKEE_SYSTEM` / `ACKEE_SYSTEM_NAMED` over functions taking
  `ackee::Query<ackee::Write<A>, ackee::Read<B>, ackee::Marked<D>, ackee::With<C>, …>`, `Res`,
  `ResMut` and `Commands&`. They iterate with structured bindings, constrained by concepts so that a
  `Read<T>` yields a `const T&`. Four compile-fail cases match the Rust suite. `ACKEE_DATA`
  must be at global scope and before the type's first use in a query.

### Tools

The editor's **Systems** panel lists module systems by stage, then layer, then label, with
their access, flags and last time. Refused declarations reach the Problems panel as load errors
do. MCP gains `scene.resources`, `scene.set_resource` and `scene.schedule`.

### 2D

Nothing here depends on a dimension. A 2D game's sprites are entities with `Transform`, so a
system moves them as it moves meshes. Data components, resources and commands are the same in
2D, and the editor and MCP tools show them the same way.

## Consequences

- A game can be all behaviours, all data and systems, or both on the same entities. `swarm`
  (`samples/swarm_rust`, `swarm_cpp`, `swarm_assets`) is the example: flocking agents as data
  and systems, and a player written as a behaviour steering through them. It passes parity in
  both languages, dynamic and packaged, and byte for byte at `ACKEE_THREADS=1`.
- Modules receive raw column pointers. A buggy C++ system can write past a chunk, as it can
  past its own objects, and a `const_cast` through `Read<T>` defeats the declared access where
  Rust's borrow checker would stop it. Nothing at run time can see either.
- Systems are not written as graphs. Graph modules keep attaching to entities and reach data
  components through reflected field access.
- Structural changes from inside a system are deferred to its commands. There is no immediate
  path.

## Addendum: what waited on this phase (2026-11-15)

- **Engine terms are a registry.** Beyond `Transform`, `GlobalTransform` and `Parent`, the
  engine adds the engine components modules may name as query terms
  (`ScriptHost::add_engine_term`: a name, writable or not, insertable by commands or not, the
  size of one value). The first is `CrowdAgent` (`AckeeCrowdAgentData`), Phase 67a's agents as
  entities ([ADR 0102](0102-crowds-step-as-data.md)'s addendum). Each term's own size is what a
  data handle copies; before, every engine handle was read as a `Transform`'s 48 bytes, past
  the end of an 8-byte `Parent`.
- **Persistent resources.** `ACKEE_DATA_PERSISTENT` (`#[resource(persistent)]`,
  `ACKEE_RESOURCE_PERSISTENT`) keeps a module resource across scene changes. Every other module
  resource is reset to its defaults by a scene change, as the globals are cleared. A later scene's
  `resources` map does not overwrite a persistent one, and a save sets it.
  - Phase 87d's named persistent values reach a resource's fields by name (`Resource.field`), so
    they are a convenience over a game's typed state ([ADR 0107](0107-game-rules.md)).
- Both were added to ABI 1.52 before it shipped, with no new call.

