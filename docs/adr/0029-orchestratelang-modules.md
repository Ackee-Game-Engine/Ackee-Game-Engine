# ADR 0029: OrchestrateLang modules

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
- **The program runs in a component.** The module defines `Orchestrator`, a normal component
  placed on an entity by scenes and prefabs. It starts the program on its first update, ticks it
  every frame and fixed step, and shuts it down when the entity is despawned. Being a component,
  it works with scenes, prefabs, saves, the editor, play-in-editor and networked play (server and
  clients each run their own instance) with no engine changes; starting one automatically per
  game can be built on this later.
- **The prelude is the engine API.** It declares `struct Vec3`, a `host engine { ... }` group and
  an empty `on message(name, payload)` handler. `ackee_orchestrate::engine` implements the host
  functions with the Rust SDK: entities (as `int` entity bits, 0 for none), positions, prefabs,
  calling functions and reading and writing fields of any component, input actions and axes,
  sounds, the status line, globals, time, networking queries, and `broadcast`. Landlines can be
  granted any of them.
- **Talking both ways.** Other components call the Orchestrator's `send(name, payload)`, which
  triggers the program's `on message` handlers on its next tick; `engine.broadcast` emits the
  Orchestrator's `message(name, payload)` event, which C++, Rust and graphs handle.
- **The component owns a current-thread Tokio runtime,** so the program's workers, event handlers
  and landline I/O run only inside its callbacks, on the engine's thread. The callback's context
  is stored in a thread-local for the length of each call, which is what host functions use.
- **Hot reload pins libraries.** Reloading destroys the component (shutting the program down) and
  unloads the old library, but Tokio's process-wide state (child-process signal handling for
  landlines, blocking threads) can outlive a program and point into that library. The module
  pins its own library on first use (`dlopen(RTLD_NODELETE)`, `GetModuleHandleExW` with
  `PIN`), so each reload leaves one old copy loaded. The recreated component has already begun
  play, so its program starts again on its next tick, from scratch.

## Consequences
- **Good:** no new loader, VM or engine plumbing; OrchestrateLang obeys every rule modules do,
  and C++, Rust and graphs reach it through the function and event machinery they already use.
- **Good:** the engine API is one file of declarations and one module of Rust, kept in sync by a
  test.
- **Cost:** building needs OrchestrateLang 0.4.0 or newer (`ACKEE_ORCHESTRATE` or the `PATH`),
  checked before generation. Its generated crates require Rust 1.89, covered by the engine's
  1.96 minimum. Version 0.3.1 also fixed self-triggering events hanging a tick.
- **Cost:** a program's state isn't saved, and restarts with its component (on hot reload, loading
  a save or respawning the entity).
- **Cost:** each hot reload of an OrchestrateLang module keeps one old library in memory until the
  process exits. Packaged games don't hot reload.
- **Not yet:** `ackee package --static` refuses OrchestrateLang modules; typed ticks
  (`on_tick(dt, input) -> Output`) aren't supported; no web builds; Python isn't bundled with
  packaged games.
