# ADR 0025: Graph modules in the script host

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Graphs compile to bytecode (ADR 0024) and run in `ackee_graph`'s VM, which reaches the
engine through a `Host` trait. To be a third gameplay language, graph components must be
components in the full sense C++ and Rust ones are: attached by type name from scenes and
prefabs, shown in the inspector, saved, replicated, hot reloaded, callable by name from other
components, and subject to the same rules (a component can't be called while its own
callback runs; RPCs go through the router; despawns wait for the end of the update).

The script host is built around the C ABI: a component type is a memory layout with fields at
offsets plus `extern "C"` function pointers, and every callback receives only the object
pointer and a context. A graph type can't be expressed that way: a construct or invoke entry
point has no way to know which graph (or which function) it belongs to without generating
code at run time.

## Decision
- **The host knows graph types.** `ScriptHost::load_graph_module(world, name, dir)` loads a
  directory of `*.graph.ron` files as a module of language `Language::Graph`
  (`ACKEE_LANGUAGE_GRAPH` names it in the ABI; no library reports it). A type record keeps
  an optional `GraphRuntime` next to its (placeholder) vtable, and object creation,
  destruction, lifecycle dispatch, calls and replication notifications branch on it. Module
  code paths are unchanged.
- **Names follow files.** A component asset `Door.graph.ron` in module `doors` is the type
  `doors.Door`; function and macro libraries are named by file too. Scenes use short type
  names as before.
- **Compiled against the live host.** A graph module's node registry is built from what is
  loaded when it loads: engine functions, engine components, the fields, functions and
  events of every other module's types (with their enums and structs under their module's
  name), other graph modules' assets, and this module's own assets. Load C++ and Rust modules
  first. A graph that doesn't load or compile fails the module load (or reload) with
  `ScriptError::GraphInvalid` and every error message; warnings are logged.
- **Memory laid out by reflection.** A graph object is host-allocated memory: a header word
  pointing at its VM state, then its variables as reflected fields at computed offsets
  (engine-allocated strings and arrays, like module objects). Everything that reads reflected
  memory (scenes, the inspector, saves, replication, `capture` / `restore`) works unchanged.
  Around every VM run the variables are read from the fields into the VM instance, and
  changed ones are written back.
- **The VM talks to the engine through the module API.** `GraphHost` implements the VM's
  `Host` with the callback context's host pointer: component calls go through `call_function`
  (and `net_call_rpc`), queries through `net_*`, input through `action_pressed` /
  `action_down`, fields through the same field locations the API uses. Graphs therefore obey
  the engine's rules for modules. Two shortcuts: a call to another graph component runs its VM
  directly (keeping every output, still marked active), and engine natives are called
  directly.
- **Lifecycle.** Dispatch fires `BeginPlay` on an instance's first update, then per update
  resumes waiting events (`vm::tick`), fires input action events, and `Tick`; `FixedTick` per
  fixed step; `EndPlay` on despawn. Component events (a module's `event_emit`, the engine's
  physics events) that some graph handles are queued when delivered and run at the start of
  the next update, so event handlers never nest inside callbacks. `notify_replicated` runs
  the variable's notify function and RepNotify events; a variable with a RepNotify event is
  flagged `REP_NOTIFY` even without a notify function.
- **Calls into graphs.** A graph function with at most one output, and every custom event, is
  a function of the type: `ScriptHost::call_function` and modules' `call_function` run it
  (routing RPCs first, as for module functions). Functions with several outputs stay callable
  from other graphs, which get every output.
- **Hot reload.** A graph module is watched by the newest modification time under its
  directory. A change recompiles the module and goes through the existing reload: capture
  properties, destroy objects, swap type records (layout, fields, functions and runtime),
  recreate objects and restore properties by name, with values still equal to the old default
  taking the new one.

## Consequences
- **Good:** graph components need nothing new from scenes, the editor, saves or replication,
  and the rules modules follow apply to graphs by construction.
- **Good:** C++ and Rust code call graph functions the way they call each other's.
- **Cost:** syncing variables around each VM run reads every variable (allocating for text and
  arrays) and compares them afterwards. It is simple and correct; a graph with many large
  variables pays for it every callback. Reading and writing fields in place from the VM is the
  optimization if profiles ask for it.
- **Cost:** a graph module compiles against what is loaded when it loads; a module loaded later
  doesn't recompile existing graph modules (a reload does).
- **Not yet:** graph components have no `ClientConnected` / `ClientDisconnected` events and
  can't emit events of their own yet. *Update 2026-12-08: both came with Phase 37f
  (`event.ClientConnected`, `event.ClientDisconnected`, `event.Emit.*`).*

## Addendum: graph modules in projects (Phase 10g)
- **Declared by projects.** `ackee.toml` lists graph modules as `[[graphs]]` tables
  (`name`, `dir` relative to the project), loaded in order after the project's module; a
  packaged game's `game.toml` lists them as `[[game.graphs]]` with directories relative to
  it. Graph modules count as gameplay modules, so a launcher may list only graphs.
- **Loaded after native modules, against every engine component.** The player and server
  take `--graph name=dir` and load graph modules after `--module`s and linked modules;
  `ackee run` passes the project's. `App::load_graph_module` (and
  `ackee_engine::load_graph_module` for a bare world, used by the editor) insert the full
  `EngineComponents` registry when it is missing, since `GamePlugin` adds it only later and
  graphs would otherwise compile against the scene crate's components alone.
- **Shipped as loose files.** `ackee package` copies each module's `*.graph.ron` files to
  `graphs/<name>/` beside the pack, and cooking leaves graph files out of packs. The virtual
  file system has no directory listing, which loading a module needs; packaged games don't
  hot reload, so nothing else would change by packing them.
- **The editor** loads a project's graph modules after its modules, and again into every
  client world of networked play. Editing a graph file reloads the module while editing or
  playing, through the host's hot reload.

## Addendum: games in graphs alone (Phase 10h)
- **Graph projects.** `language = "graph"` in `ackee.toml` is a project without a module
  library. It lists at least one `[[graphs]]` module, which may use the project's name.
  `ackee build` loads its graph modules in a bare app and fails with their errors; `run` and
  `edit` pass no `--module`; `package` ships the stock player and the graphs (and refuses
  `--static`). `ackee new --lang graph` creates one with a `Rotator` graph.
- **Engine functions for a component.** Natives are either world functions (callable by
  tools through `ScriptHost::call_native`) or context functions, which run only inside a
  component's callback and call the module API with that callback's host pointer: `axis`,
  `action_pressed` / `action_down`, `location` / `rotation` / `set_location` / `set_rotation`
  (read, change and write the world transform, like `transform_mut`), `move_character`,
  `play_animation`, `overlaps`, `entity_name`, `despawn`, `ui_screen_size` / `ui_rect` /
  `ui_text`, `save_game` / `load_game`, `elapsed` and `random`. Going through the API rather
  than the world gives graphs networked input, deferred despawns and the SDKs' transform
  semantics (writing the `Transform` engine component normalizes its rotation, which the API
  doesn't). An entity argument of 0 is the calling component's entity, like `Target` pins.
- **Math the SDKs use.** `ToRadians` / `ToDegrees`, `RotationX/Y/Z` (`Quat::from_rotation_*`)
  and `LookAt` (the SDKs' `Transform::looking_at`, operation for operation) join the math
  nodes, so a graph can compute the same floats as C++ and Rust code.
- **Update order.** Component types update in registration order, and modules register
  theirs by name (C++ static initializers run in link order); graph modules do the same, so
  no ordering setting is needed for parity.
- **Parity.** `graph = true` in `samples/parity.toml` adds `samples/<name>_graph` to the
  comparison (every language must match the first; graphs are packaged but never linked).
  `samples/demo_graph` plays the demo's recorded input with a report and screenshot identical
  to demo_cpp's and demo_rust's.
