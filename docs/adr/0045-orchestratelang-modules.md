# ADR 0045: OrchestrateLang modules

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
OrchestrateLang (github.com/Immanuel-Fowler/OrchestrateLang) is a language for coordinating
concurrent work: workers, events and stateful services are language constructs. It compiles to
Rust on Tokio, and `orchestrate build --lib` generates a library crate a host drives with
`tick` / `fixed_tick`, `trigger_<event>` and a generated `Host` trait for callbacks. Its
landline serverlets run handlers in Python.

Ackee Game Engine wants OrchestrateLang in two roles: a **scripting layer** that coordinates
components written in C++, Rust and graphs (and Python through landlines), and a **gameplay
language** a project can use on its own. The engine already runs C++ and Rust, so Python is the
only language OrchestrateLang needs to add.

A generated OrchestrateLang crate is Rust code specific to one program, so it has to be compiled
and linked into something. The player, server and editor are prebuilt, and load gameplay as
module libraries over the C ABI.

## Decision
- **An OrchestrateLang program builds into an ordinary Rust module.** `ackee build` merges the
  entry file with the engine's prelude (`sdk/rust/ackee_orchestrate/src/prelude.orch`), runs
  `orchestrate build --lib` into `<project>/.ackee/orchestrate/<module>/scripts`, and builds a
  generated module crate beside it whose `lib.rs` is `ackee_orchestrate::module!("<module>")`.
  From there the player, server, editor, hot reload and packaging handle it like any module. It
  reports `ACKEE_LANGUAGE_ORCHESTRATE` (4) and is validated like a Rust module.
- **Two ways to use it.** `language = "orchestrate"` makes the program the project's module,
  named after the project. An `[orchestrate]` table in a C++, Rust or graph project builds a
  second module, `<project>_orch`, loaded after the project's module and before graph modules
  (so graphs compile against its component). `entry` defaults to `scripts/main.orch`.
- **The program runs in a component, but belongs to the world.** The module defines
  `Orchestrator`, a normal component placed on an entity by scenes and prefabs. It starts the
  program on its first update, ticks it every frame and fixed step, and shuts it down when the
  entity is despawned. Being a component, it works with scenes, prefabs, saves, the editor,
  play-in-editor and networked play (server and clients each run their own world, and so their
  own program) with no engine changes.

  **One program, one runtime, per module per world.** An Orchestrate program is a scripting
  layer for the whole world, not a behaviour attached to a thing in it: its workers, events,
  tasks and landlines all live inside that one program. So the first Orchestrator of a module to
  begin play in a world claims it and starts the runtime; a second Orchestrator of the same
  module in the same world is refused, logs an error naming the entity that already has it, and
  stays stopped (`is_running` false, `is_duplicate` true) without building a runtime of its own.
  Put gameplay in the program's own workers and handlers rather than an Orchestrator per entity.
- **The prelude is the engine API.** It declares `struct Vec3`, a `host engine { ... }` group and
  an empty `on message(name, payload)` handler. `ackee_orchestrate::engine` implements the host
  functions with the Rust SDK: entities (as `int` entity bits, 0 for none), positions, prefabs,
  calling functions and reading and writing fields of any component, input actions and axes,
  sounds, the status line, globals, time, networking queries, and `broadcast`. Landlines can be
  granted any of them.
- **Talking both ways.** Other components call the Orchestrator's `send(name, payload)`, which
  triggers the program's `on message` handlers on its next tick; `engine.broadcast` emits the
  Orchestrator's `message(name, payload)` event, which C++, Rust and graphs handle.
- **The program owns one current-thread Tokio runtime,** so its workers, event handlers and
  landline I/O run only inside the owning component's callbacks, on the engine's thread. The
  callback's context is stored in a thread-local for the length of each call, which is what host
  functions use.
- **Ownership is recorded per world, and the ABI grew a world id to make that possible.** A
  module library is loaded once per process while its components live in worlds — a game,
  play-in-editor with a client world beside it, several worlds in one test — and nothing in the
  ABI said which world a callback belonged to. `AckeeContext.host` is a per-callback stack value,
  not an identity, and the only world-scoped store a module could reach was `Globals`, which is
  captured into save files. So ABI 1.10 appends `world_id(host) -> u64`, backed by a counter
  assigned in `ScriptHost::new`: unique in the process, never reused (an address could be), and
  stable for the world's life. `ackee_orchestrate` keeps a `Mutex<BTreeMap<WorldId, Entity>>` in
  its own library, so two worlds never share an owner and two Orchestrate modules in one world
  each get their own program. Each session remembers its claim, so end of play, a failed start or
  tick, `stop_orch()` and `Drop` all release it exactly once — `Drop` has no context to ask.
- **The runtime gets only the drivers the program needs, and the compiler says which.** Tokio's
  IO driver is what child processes (landline serverlets, the TypeScript bridge) are built on,
  and with it enabled every tick's `block_on` parks the thread through the operating system's
  poller: about 12.7 us a frame on an M2, ten times everything else an update does. So
  the generated crate's `NEEDS_IO_DRIVER` (OrchestrateLang 0.6.1: true when a landline or a
  secret serverlet starts a child process, in the entry file or an imported module) decides
  whether the runtime enables it, and `[orchestrate] io_driver = true` in `ackee.toml` can
  only force it on. The compiler's answer covers what the entry never names, and starting on
  a runtime that lacks a needed driver is an error it reports rather than a hang. An
  in-process program's ticks park on a condvar when they park at all: since 0.7.0 the module
  ticks through `tick_sync`, which runs a body that never waits on the calling thread with no
  coordinator task, command, reply or park, and falls back to `block_on` only for one that does
  instead. The timer driver is always on; `sleep` and landline budgets need it and it costs
  nothing per tick.
- **Hot reload pins libraries.** Reloading destroys the component (shutting the program down) and
  unloads the old library, but Tokio's process-wide state (child-process signal handling for
  landlines, blocking threads) can outlive a program and point into that library. The module
  pins its own library on first use (`dlopen(RTLD_NODELETE)`, `GetModuleHandleExW` with
  `PIN`), so each reload leaves one old copy loaded. The recreated component has already begun
  play, so its program starts again on its next tick, from scratch. The reload frees the world's
  claim when the old component drops, and the new library copy starts with an empty registry, so
  exactly one program exists before the reload and one after.

## Consequences
- **Good:** no new loader, VM or engine plumbing; OrchestrateLang obeys every rule modules do,
  and C++, Rust and graphs reach it through the function and event machinery they already use.
- **Good:** the engine API is one file of declarations and one module of Rust, kept in sync by a
  test.
- **The generated crate is named after its module** (`<module>_scripts`, depended on as
  `scripts`). Cargo hashes a path package's artifacts from its name and workspace-relative path,
  so two projects' crates both called `scripts` collide in one target directory (a global
  `CARGO_TARGET_DIR`), and the second build would link the first project's program.
- **Cost:** building needs OrchestrateLang 0.7.0 or newer, tested against 0.15.1 (`ACKEE_ORCHESTRATE` or the `PATH`),
  checked before generation. Its generated crates require Rust 1.89, covered by the engine's
  1.96 minimum. Version 0.3.1 also fixed self-triggering events hanging a tick.
- **Cost:** a program's state isn't saved, and restarts with its component (on hot reload, loading
  a save or respawning the entity).
- **Cost:** a scene with two Orchestrators of one module silently ran two runtimes before; now the
  second is refused and says so. A project that relied on per-entity programs has to move that
  work into the one program, which is the model OrchestrateLang is built for.
- **Cost:** the world's program is owned by whichever Orchestrator begins play first. Which entity
  that is only matters for the error message; the program itself is the world's.
- **Cost:** each hot reload of an OrchestrateLang module keeps one old library in memory until the
  process exits. Packaged games don't hot reload.
- **Not yet:** `ackee package --static` refuses OrchestrateLang modules; typed ticks
  (`on_tick(dt, input) -> Output`) aren't supported; no web builds; Python isn't bundled with
  packaged games.
