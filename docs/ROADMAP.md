# Ackee Engine Roadmap

Language baselines apply to every phase: **C++20 or newer** and **Rust edition 2024 or newer**. Every scripting sample ships in both Rust and C++.

## Phase 0: Foundation
- [x] Architecture doc, roadmap, and first ADRs
- [x] Cargo workspace (edition 2024, rust-version 1.89) with crate skeletons
- [x] C++20+ SDK stub: headers, `import ackee;` module, CMake package, C++17 rejection test
- [x] CI: Rust on Windows and Linux (1.89 and stable), edition guard, C++ matrix (MSVC / Clang 18 / GCC 13–14 × C++20 / 23 / 26)
- [x] Toolchain installed locally; Rust (1.89 and stable) and the C++ SDK (MSVC, C++20/23, modules) pass locally
- [ ] Push to GitHub and get CI green (the Linux GCC/Clang jobs have not run yet)

**Done when:** `cargo build`, `cargo clippy -D warnings` and `cargo test` pass; CI is green; the edition guard rejects an edition 2021 crate; C++17 builds are rejected.

## Phase 1: Core runtime. Milestone: "Spinning Cube"
- [x] `ackee_core`: math (glam), logging, time and fixed timestep, generational handles and `Pool`
- [x] `ackee_ecs`: archetype storage, runtime (foreign) component registration, bundles, typed queries, resources; tests pass under Miri
- [x] `ackee_platform`: window config and input state
- [x] `ackee_render`: wgpu 30 setup (window surface or offscreen), textured and lit forward pipeline, `Camera` / `DirectionalLight` / `MeshRenderer` components, pixel readback
- [x] `ackee_asset`: glTF 2.0 import (meshes, materials, embedded images); sample `samples/assets/cube.gltf`
- [x] `ackee_scene`: `Transform`
- [x] `ackee_engine`: `App`, `Plugin`, startup and per-frame systems, windowed and headless run loops
- [x] Verified on Windows (RTX 4070 / Vulkan): headless render test, screenshot, and 180 frames in a real window
- [ ] Verified on Linux (runs in CI via lavapipe once the repo is pushed)

**Done when:** a lit, textured glTF cube spins in a window on Windows and Linux (`cargo run -p ackee_player --example spinning_cube`).

## Phase 2: Dual-language scripting. Milestone: "Hello C++ and Rust"
- [x] `ackee_reflect`: property types, field descriptors, capture/restore
- [x] `ackee_script_api` V1: C ABI for entities, transforms, input, logging, time; cbindgen header checked by a test
- [x] `ackee_script_host`: module loading and validation, heap-allocated script objects, lifecycle callbacks, deferred despawn, panic/exception containment, hot reload that keeps changed properties and applies new defaults
- [x] C++20 SDK: `ackee::Component`, `ACKEE_PROPERTY`, `ACKEE_REGISTER`, RAII `transform()`, `std::format` logging, `import ackee;`, `find_package(ackee)` → `ackee::sdk` + `ackee_add_module()`
- [x] Rust SDK: `#[derive(Component)]` with `#[property]`, `Behaviour`, `Context`, `ackee::module!` (edition 2024 enforced at compile time)
- [x] `ackee_cli`: `ackee new` (C++ or Rust), `ackee build`, `ackee run`
- [x] `ackee_player --module ... --component ...`; `ScriptPlugin` for apps
- [x] `samples/spinner_cpp` and `samples/spinner_rust`
- [ ] Rust static-link mode for shipping builds (planned with `ackee package`, Phase 5)
- [ ] Verified on Linux and with GCC/Clang (CI)

**Done when:**
- [x] The same Spinner component exists in C++ and in Rust, and editing either one and rebuilding updates the running game (verified live on Windows with `ackee run` + `ackee build`; the two render byte-identical frames).
- [x] The SDK behaviour/ABI test builds in C++20, 23 and 26 (C++20/23 verified locally with MSVC; 26 and GCC/Clang in CI).
- [x] C++20 and C++23 modules load together in one process.
- [x] `ackee build` rejects an edition 2021 game crate (before compiling; the SDK macro and the engine loader also refuse it).

## Phase 3: Gameplay systems. Milestone: "Playable Demo" (Rust and C++) ← *current*
- [x] Scenes and prefabs (RON): meshes, PBR materials, cameras, lights, physics, character controllers, gameplay components with property overrides; unqualified component names so one scene serves both languages
- [x] Physics (rapier3d 0.35): rigid bodies, colliders, sensors, kinematic character controller that pushes dynamic bodies, raycasts, overlaps, fixed 60 Hz step
- [x] Input action maps and axes (RON), frame-indexed input recording and replay
- [x] Audio (kira 0.12) on a dedicated thread, silent fallback for headless/CI
- [x] Rendering: metallic-roughness PBR, directional light with PCF shadow map, HDR target, bloom, ACES tonemapping, emissive
- [x] Save/load (scene snapshot with script properties, velocities and globals)
- [x] Asset hot reload: textures, glTF meshes and the scene file
- [x] Scripting API 1.1 (additions only): names, globals, input actions, physics, sounds, status text, prefab spawning, save/load; both SDKs
- [x] Demo: `samples/demo_rust`, `samples/demo_cpp`, `samples/demo_assets` with `PlayerController`, `CameraFollow`, `Pickup`, `ScoreManager`
- [ ] Verified on Linux (CI)

The demo is a small third-person physics game: move and jump, push crates, collect six pickups, sound effects, and quick save/load (F5/F9).

**Done when:**
- [x] Both demos are playable and hot-reload.
- [x] With the same recorded input, both reach the same score and positions: the parity test compares simulation reports, and CI also compares rendered screenshots (byte-identical on Windows).

## Phase 4: Editor. Milestone: "Ackee Editor"
egui editor with a docked layout: viewport with gizmos, hierarchy, reflection-driven inspector (C++ and Rust properties), content browser, play-in-editor with scene snapshot and restore, undo/redo, and project settings.

## Phase 5: Production readiness
Asset cooking and `ackee package`, skeletal animation, particles, in-game UI, 2D sprite renderer, profiler integration, documentation site, more samples.

## Future and stretch
Networking and replication, visual scripting, macOS and Web, terrain, clustered lighting and GI. Optionally, a restricted C++→Rust conversion tool for porting math and utility code.
