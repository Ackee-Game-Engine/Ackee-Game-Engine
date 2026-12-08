# ADR 0004: Heap-allocated script objects with reflected hot reload

- **Status:** Accepted (the V1 property model, plain `(name, type, offset)` triples, was extended by [ADR 0012](0012-reflection-v2.md); [ADR 0151](0151-data-and-systems.md) adds data components and systems beside behaviours)
- **Date:** 2026-09-12

## Context
Gameplay components from C++ and Rust modules live on ECS entities. The ECS moves component bytes when archetypes change (ADR 0002). Many ordinary C++ classes cannot survive being moved with `memcpy`: polymorphic classes are fine in practice, but libstdc++'s `std::string` points into itself. Hot reload also has to replace an object's code (and possibly its layout) while the entity keeps its identity.

## Decision
- Script objects are allocated by the engine on the heap (size and alignment from the module description) and constructed in place by module code. The ECS stores a `ScriptSlot { object, ty, begun }` (`crates/ackee_script_host/src/slot.rs`), which is safe to move.
- Type records are owned by the host, never freed or moved, and hold the function pointers of the currently loaded code. A reload swaps the pointers.
- Properties are reflected as `(name, type, offset)` triples. Only plain types are supported in V1 (bool, integers, floats, Vec3, Quat).
- A reload captures properties, destroys old objects, unloads the old library, constructs new objects, and restores properties by name and type. Values still equal to the old default take the new default (Unreal-style default propagation). Non-reflected members are reinitialized.
- Libraries are loaded from shadow copies so compilers can overwrite the originals, and a failed load leaves the previous version running.

## Consequences
- **Good:** any C++ class works as a component; hot reload works identically for C++ and Rust; layout changes between reloads are handled.
- **Good:** one broken build or throwing callback never takes down the game.
- **Cost:** one pointer indirection per script call and a heap allocation per script instance. Data-heavy systems should use native ECS components instead of scripts.
- **Cost:** non-reflected state is lost on reload. Anything that should survive must be a property.
- A dropped `ScriptHost` leaks its libraries (instead of unloading code that live objects may still need); `unload_all` gives a clean shutdown.
