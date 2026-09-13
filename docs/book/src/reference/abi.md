# The C ABI and versioning

Gameplay modules never link against the engine. When the engine loads a module, it calls the
module's `ackee_module_init` with a table of C function pointers (`AckeeApi`). The module
registers its component types in return. The SDKs hide this, but it explains the rules below.

## Why a C ABI

A plain C interface is the only one that MSVC, Clang, GCC and Rust all agree on. Because of it:

- a module built with any supported compiler, in C++20, 23 or 26, loads into the same engine;
- the engine and the game are built separately, so a gameplay change never recompiles the engine;
- modules can be unloaded and reloaded while the game runs.

Only handles (entities are generational indices), plain structs and function pointers cross the
boundary. The engine checks every handle, so a stale entity makes a call return an error
instead of crashing. Rust panics and C++ exceptions are caught on their own side of the
boundary and logged.

## Versions

The API version is `major.minor` (currently **1.2**). A module records the version it was built
against:

- the **major** version must match the engine's exactly;
- the engine's **minor** version must be at least the module's.

Minor versions only ever *append* functions to the end of the table and never change existing
ones, so modules built against 1.0 or 1.1 keep working with a 1.2 engine.

| Version | Added |
|---|---|
| 1.0 | Entities, transforms, input keys, logging, time, component registration and reflection |
| 1.1 | Names, globals, input actions and axes, physics, sounds, status text, prefabs, save/load |
| 1.2 | Mouse, seeded random numbers, UI drawing, particles, skeletal and sprite animation, profiling scopes |

Rust modules additionally record the edition and compiler they were built with; the engine
refuses modules older than edition 2024.

## The header

`sdk/cpp/include/ackee/ackee_api.h` is generated from the Rust definitions in
`crates/ackee_script_api` by cbindgen, and a test fails if the checked-in header is out of date.
To add an engine function:

1. Append it to `AckeeApi` in `ackee_script_api` and bump the minor version.
2. Implement it in `ackee_script_host` and add it to the host table.
3. Regenerate the header with `ACKEE_BLESS=1 cargo test -p ackee_script_api --test header`.
4. Wrap it in both SDKs (`sdk/rust/ackee` and `sdk/cpp/include/ackee`) and the `ackee.cppm`
   module, and cover it in the SDK tests.

See [ADR 0001](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0001-c-abi-over-cxx.md)
and [ADR 0004](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/adr/0004-script-object-model.md).
