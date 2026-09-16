# ADR 0016: Linking gameplay modules into the player

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
Gameplay modules are shared libraries the engine loads through the C ABI (ADR 0001, ADR 0004).
ADR 0006 deferred static linking. Two later targets need it:
- **Browsers** can't load native libraries (Phase 11).
- **Signed macOS builds** are simpler without separately signed libraries.

A linked module must behave exactly like the library version, in both languages. Otherwise the
parity guarantees don't carry over to shipped games.

## Decision
- **Host.** `ScriptHost::register_static(world, name, init)` takes the module's entry point.
  - It validates the description like a loaded library, and checks that the module reports
    `name`.
  - Static modules never hot reload: `reload_module` returns `ScriptError::StaticModule`, and
    polling skips them.
  - `App::register_static_module` wraps it.
- **Player as a library.** `ackee_player` exposes `main_with(&[StaticModule])`, and its binary
  calls it with no modules.
  - `game.toml` gains `linked = ["name"]`.
  - A player that lacks a module the game lists refuses to start.
- **Rust.**
  - `ackee::module!` emits `ackee_module_init` through an internal macro whose definition
    depends on the SDK's `static-link` feature: exported with `#[no_mangle]`, or a plain
    `pub` function when linking. Two linked modules then don't clash on the symbol.
  - A feature (evaluated in the SDK) is used instead of `cfg(ackee_static)` (evaluated in
    every module crate, where it triggers `unexpected_cfgs`). An item-level `allow` doesn't
    silence that lint for `cfg_attr`.
  - Module crates add `rlib` to their crate types; new projects and the samples have it.
- **C++.**
  - `ackee_add_module(<target> ... STATIC)`, or `-DACKEE_STATIC_MODULES=ON` for a whole
    project, builds a static library. Its entry point is `ackee_module_init_<name>`, and it uses
    the DLL C runtime that Rust uses.
  - The library is linked whole (`static:+whole-archive`), because components register from
    static initializers that an ordinary static link would drop.
  - One C++ module per executable: two would share the SDK's inline registration tables.
- **`ackee package --static`** generates a Cargo package in `<project>/build-static/player/`:
  - It depends on `ackee_player` (with `deterministic` when the project asks for it), and on
    the Rust module, or for C++ uses a build script that links the static library.
  - It copies the engine's `Cargo.lock` so dependency versions don't move.
  - It builds in release into `<engine>/target/ackee-static`, shared by all projects.
- **Component order.** A module's components now register, and so run each frame, in name
  order.
  - Before, they ran in declaration order: the `module!` list in Rust, and static-initializer
    order in C++, which follows link order.
  - The first static C++ Blaster differed from the library build in one explosion's position.
    The update order had changed with the link order.
  - Sorting makes the order independent of how a module is built, for both languages.

## Consequences
- **Good:** `ackee parity` packages Blaster statically in C++ and Rust, and both runs are
  byte-identical to the library builds. So are all other samples, with the new component order.
- **Good:** packaging a second game statically reuses the engine build. A C++ game packages in
  seconds after the first.
- **Cost:**
  - The first static package compiles the engine in release (about 1.5 minutes on the
    reference machine).
  - Each project gets its own build tree.
- **Cost:** components that relied on their declaration order for update order now run in name
  order. None of the samples did.
- **Not yet:**
  - Several C++ modules in one executable.
  - Linked GCC and Clang builds (untested without a Linux machine; the build script links
    `stdc++`, or `c++` on Apple targets).
  - The web player, which will use this. (*Update:* the web player and macOS builds, Phase 11,
    were deferred; static linking stays in use for `ackee package --static` and `ackee parity`.)
