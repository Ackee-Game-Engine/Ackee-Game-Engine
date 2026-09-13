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
- [ ] Rust static-link mode for shipping builds (deferred; see Phase 5 and [ADR 0006](adr/0006-content-packs.md))
- [ ] Verified on Linux and with GCC/Clang (CI)

**Done when:**
- [x] The same Spinner component exists in C++ and in Rust, and editing either one and rebuilding updates the running game (verified live on Windows with `ackee run` + `ackee build`; the two render byte-identical frames).
- [x] The SDK behaviour/ABI test builds in C++20, 23 and 26 (C++20/23 verified locally with MSVC; 26 and GCC/Clang in CI).
- [x] C++20 and C++23 modules load together in one process.
- [x] `ackee build` rejects an edition 2021 game crate (before compiling; the SDK macro and the engine loader also refuse it).

## Phase 3: Gameplay systems. Milestone: "Playable Demo" (Rust and C++)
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
- [x] `ackee_editor_core` (no UI, Rust 1.89): scene documents, undo/redo with merged drags, entity-by-entity world sync, prefab overrides, picking, scene camera, asset classification, background builds, play-in-editor
- [x] `ackee_editor` (egui 0.36, Rust 1.96): docked layout (egui_dock), menus, toolbar, shortcuts, dialogs
- [x] Viewport: scene and game cameras, fly/orbit/pan/zoom, click to select, translate/rotate/scale gizmo (transform-gizmo-egui) with local/world and snapping, grid, selection bounds, camera and light markers, drag-and-drop placement of prefabs and models
- [x] Hierarchy: create presets, select, rename, reorder, duplicate, delete, filter; prefab instances marked
- [x] Inspector: every engine component (mesh, material, camera, light, rigid body, collider, character controller) and reflected gameplay properties from C++ and Rust modules, with language badges, overrides, reset, add and remove
- [x] Content browser: folders, scenes, prefabs, models, textures, sounds; open scenes, place assets, assign textures by drag and drop
- [x] Play, pause, step and stop, with the scene restored on stop; the game gets keyboard input while playing
- [x] Scene settings (exposure, bloom, gravity, globals, saved in the scene) and project settings (`ackee.toml` `[game]` and `[window]`, comments preserved)
- [x] Console with engine log and build output; Build button runs `ackee build` and the module hot-reloads
- [x] `ackee edit <project>`; headless editor screenshots (`--screenshot`) used by tests and CI
- [ ] Multi-selection and parenting (needs a transform hierarchy in the scene format)
- [ ] Verified on Linux (CI)

**Done when:**
- [x] The demo level can be edited, undone, played and saved in the editor for both the C++ and Rust projects (verified by `crates/ackee_editor_core/tests/editor.rs` and interactively on Windows).
- [x] The inspector shows identical reflected properties for the C++ and Rust implementations of the demo components.

## Phase 5: Production readiness. Milestone: "Ship a game" ← *current*
- [x] Skeletal animation: glTF skins and clips, GPU skinning (forward and shadow passes), `Animator` with cross-fades; the demo's player is an animated robot (Idle, Walk, Wave)
- [x] 2D: orthographic `Camera2d`, sprites with layers, tint, flipping, sprite sheets and frame animations
- [x] Particles: CPU-simulated, seeded emitters with bursts, cones, areas, gravity, drag, size and color over life, additive or alpha, one-shot prefabs that despawn themselves
- [x] In-game UI: immediate-mode rectangles, text (fontdue, bundled Hack font) and images in resolution-independent UI units ([ADR 0007](adr/0007-immediate-mode-ui.md))
- [x] Scripting API 1.2 (additions only): mouse, seeded random numbers, UI, particles, sprite and skeletal animation, profiling scopes; both SDKs
- [x] Profiler: per-frame scopes for systems, component types and render passes; the editor's Profiler tab; Chrome traces from the player (`--profile`)
- [x] Editor: sprites, 2D cameras, particles and animators in the inspector, hierarchy presets and viewport picking; viewport-relative mouse input while playing; Project > Package Game
- [x] Asset cooking and packaging: `ackee_vfs` content packs, cooked glTF models, scene/prefab/input validation, `ackee cook`, `ackee package`, `game.toml` launcher, per-user save directories ([ADR 0006](adr/0006-content-packs.md))
- [x] Sample: Ackee Blaster, a 2D arcade game in `samples/blaster_rust` and `samples/blaster_cpp`
- [x] Documentation site: the Ackee book (mdBook, `docs/book`), built in CI, published to GitHub Pages on demand
- [ ] Rust static-link mode for shipping builds (deferred: packaged games load release modules through the C ABI)
- [ ] Gamepads (gilrs), retained-mode UI widgets, GPU particles
- [ ] Verified on Linux (CI)

**Done when:**
- [x] A game can be packaged into a folder that runs with a double-click: `ackee package` output starts from `game.toml` and plays the recorded Blaster session with the same report and frame as the loose files (tests and CI).
- [x] The 2D sample exists in C++ and Rust, and both play and render identically from the same replay.
- [x] The book covers getting started, every engine feature in both languages, the tools and the file formats.

## Future and stretch
Networking and replication, visual scripting, macOS and Web, terrain, clustered lighting and GI. Optionally, a restricted C++→Rust conversion tool for porting math and utility code.
