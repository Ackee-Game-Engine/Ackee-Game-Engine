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
- [x] Rust static-link mode for shipping builds (done in Phase 6, [ADR 0016](adr/0016-static-module-linking.md))
- [x] Verified with GCC/Clang: the C++ SDK builds and passes its tests with GCC 13, GCC 14 and Clang 18 in C++20/23/26 (`scripts/ci-local.sh cpp-sdk-linux`, in WSL), and the C++ samples build as shared and static modules with GCC 14 and Clang 18. (The Rust side on Linux is still unverified.)

**Done when:**
- [x] The same Spinner component exists in C++ and in Rust, and editing either one and rebuilding updates the running game (verified live on Windows with `ackee run` + `ackee build`; the two render byte-identical frames).
- [x] The SDK behaviour/ABI test builds in C++20, 23 and 26 (C++20/23 with MSVC; C++20/23/26 with GCC 13/14 and Clang 18 in WSL).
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
- [x] Multi-selection and parenting (done in Phase 6, with the transform hierarchy)
- [ ] Verified on Linux (CI)

**Done when:**
- [x] The demo level can be edited, undone, played and saved in the editor for both the C++ and Rust projects (verified by `crates/ackee_editor_core/tests/editor.rs` and interactively on Windows).
- [x] The inspector shows identical reflected properties for the C++ and Rust implementations of the demo components.

## Phase 5: Production readiness. Milestone: "Ship a game"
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

## Beyond Phase 5: plan overview
Phases 6–13 turn the former stretch list into scheduled work: networking and replication, visual scripting, macOS and Web, terrain, clustered lighting and GI, plus advanced physics and ragdolls.

They build on what Phase 5 shipped:
- skeletal animation (`Animator` with cross-fades, GPU skinning up to 64 joints)
- 2D sprites, CPU particles, and immediate-mode UI (ADR 0007)
- scripting API 1.2
- the frame profiler (editor Profiler tab, Chrome traces)
- `ackee_vfs` content packs, cooked models, `ackee cook` / `ackee package` and `game.toml` (ADR 0006)
- shared test support in `crates/ackee_engine/tests/support/`
- the Ackee book

Phase 5 left static linking of gameplay modules unfinished (packaged games still load modules through the C ABI), along with gamepads, retained-mode UI and GPU particles. The web needs static linking, so Phase 6 picks it up.

### Rules for Phase 6 onward
- **Both languages:** every sample ships as `samples/<name>_rust` and `samples/<name>_cpp` (plus `samples/<name>_assets`), with a parity test built on a shared harness. The test compares simulation reports; CI also compares screenshots, byte-identical on the same machine.
- **Append-only ABI:** functions are only appended to `AckeeApi`. The V1 descriptor structs (`AckeeModuleDesc`, `AckeeComponentInfo`, `AckeeFieldInfo`) have no size field, so they are frozen. New module data goes into extension tables gated by `abi_minor`. A module built against ABI 1.1 must keep loading (compatibility test).
- **Render tiers:** every rendering feature states what it does on the **Full** tier (Vulkan / DX12 / Metal / WebGPU: compute and storage buffers) and on the **Downlevel** tier (WebGL2: no compute, no storage buffers). Runtime crates must pass `cargo check --target wasm32-unknown-unknown`.
- **Determinism:** simulation features keep replays deterministic. With `[physics] deterministic = true` in `ackee.toml`, world hashes match across Windows, Linux, macOS and wasm.
- **Toolchains:** new runtime crates use edition 2024 and MSRV 1.89. UI crates may require the editor toolchain (1.96).

### Planned ABI minors
Phases that run in parallel take the next free minor when they merge, so the numbers from 1.3 on are the intended order, not fixed.

| Minor | Phase | Adds |
|---|---|---|
| 1.2 | 5 (done) | Mouse, seeded random numbers, UI, particles, sprite and skeletal animation, profiling scopes |
| 1.3 | 6 (done) | Module extension tables (ADR 0011), `on_fixed_tick`, fixed tick and step length, local transforms and parenting |
| 1.4 | 6 (done) | Reflection v2 (ADR 0012): string, array, enum, struct, entity, asset and matrix properties with metadata; function and event tables; `call_function`, `event_emit`, `component_get_field` / `component_set_field`; engine-allocated strings and arrays |
| 1.5 | 8 | Forces, torques, impulses at a point, angular velocity, shape casts, layer-masked queries, joint motors |
| 1.6 | 8 | Ragdoll control: modes, state, impulses on bones, strength, bone transforms, getting up, rays naming the bone hit |
| 1.7 | 9 | Network roles, authority and ownership, `net_spawn`, RPC calls, `on_rep_notify`, client connection callbacks (per-connection input needed no ABI change) |
| 1.8 | 10–11 | `ACKEE_LANGUAGE_GRAPH`, platform queries, save-store access |
| 1.9 | 12 | Terrain height, normal and layer queries |

### Dependencies
```mermaid
graph TD
  P5["5 Ship a game (done)<br/>packs, packaging, skeletal animation, particles, UI"] --> P6["6 Solid Ground<br/>hierarchy, reflection v2, schedule, render graph, physics snapshots"]
  P6 --> P7["7 Lights On<br/>clustered lighting, CSM, IBL, baked GI"]
  P6 --> P8["8 Ragdoll Playground<br/>joints, layers, CCD, ragdolls"]
  P5 -->|skeletal animation| P8
  P6 --> P9["9 Net Arena<br/>replication"]
  P8 -.->|networked ragdolls, rewind| P9
  P6 --> P10["10 Graphs<br/>visual scripting"]
  P9 -.->|RPC nodes, replicated variables| P10
  P7 --> P11["11 Everywhere<br/>macOS and Web"]
  P9 --> P11
  P10 --> P11
  P7 --> P12["12 Open World<br/>terrain"]
  P8 -->|heightfields| P12
  P11 --> P12
  P7 --> P13["13 Global Illumination<br/>DDGI"]
  P12 --> P13
```
After Phase 6 there are three parallel tracks: rendering (7), physics then networking (8 → 9), and visual scripting (10). Dashed edges are soft: the phase can start first and adds the linked items when the other phase lands. Web (11) comes after all three so it can check each of them on both tiers. Terrain and dynamic GI come last, and their **Done when** criteria include the web tiers.

## Phase 6: Engine foundations v2. Milestone: "Solid Ground"
Internal work that networking, graphs, ragdolls, terrain and web would otherwise each redo on their own.

**Builds on Phase 5:** `ackee_vfs` packs and cooking, `ackee package` / `game.toml`, `Animator`, the profiler, and the test support in `crates/ackee_engine/tests/support/`.

- [ ] **Foundations Phase 5 did not cover**
  - [x] **Parity harness as a sample list:** `samples/parity.toml` (parsed by `ackee_project::parity`). `ackee parity` runs every listed sample in C++ and Rust with the same replay and requires byte-identical screenshots and reports, for dynamic and packaged builds; `crates/ackee_engine/tests/parity.rs` simulates the replayed samples headless from the same table; `scripts/ci-local.sh parity` runs `ackee parity`.
  - [x] **Transform hierarchy** (`crates/ackee_scene/src/hierarchy.rs`, [ADR 0009](adr/0009-transform-hierarchy.md))
    - [x] `Parent` and `Children` components. `Transform` becomes local, and `propagate_transforms` computes `GlobalTransform` for entities in hierarchies only, so flat scenes keep their components and archetype order.
    - [x] Physics simulates in world space and writes local transforms back; the renderer draws world transforms.
    - [x] Nested `children` in the scene format, saves and prefabs; flat files are unchanged.
    - [x] ABI transform calls keep world-space meaning; local-transform, parent and child calls are added (ABI 1.3, both SDKs). Despawning an entity despawns its children.
    - [x] Editor tree view, multi-selection and drag reparenting that keeps world transforms, with undo. This closes the open Phase 4 item.
  - [x] **Asynchronous sources for `ackee_vfs`**
    - A `Source` trait behind the (still process-global) mount table: `Pack` and `DirectorySource` now, `Http` in Phase 11. `mount_source` mounts any source; later mounts win.
    - `read_async` returns a `Pending` (poll, await or wait) served by a small I/O worker pool, inline on wasm32. `ackee_asset::AssetLoader<T>` reads asynchronously and decodes images, models and text on the workers, polled per frame. The game plugin keeps its synchronous spawn-time loads so replays stay frame-exact.
    - The disk fallback is the default `disk` feature; builds without it only see mounted sources, and that configuration builds for wasm32 (`wasm-check`).
  - [x] **Static-link module mode** (deferred in Phase 5, ADR 0006)
    - `ScriptHost::register_static(world, name, init)` (and `App::register_static_module`) next to libloading; static modules never hot reload.
    - Rust: with the SDK's `static-link` feature, `ackee::module!` emits `ackee_module_init` as a plain public function instead of an exported symbol (a feature instead of `cfg(ackee_static)`, which would warn in every module crate). Module crates add `rlib` to their crate types.
    - C++: `ackee_add_module(<name> STATIC)` or `-DACKEE_STATIC_MODULES=ON` builds a static library with `ackee_module_init_<name>`, linked whole. One C++ module per executable.
    - `ackee package --static` generates a player crate (`ackee_player` is now a library too) that links the module in; `game.toml` lists it under `linked`. `ackee parity` compares static packages for samples marked `static = true`.
    - Required on the web, and preferred for signed macOS builds.
- [x] **Reflection v2** (`crates/ackee_reflect`, [ADR 0012](adr/0012-reflection-v2.md))
  - New types: `String`, `Entity` reference, `Enum`, `Vec2`, `Vec4`, `Color`, `Mat4`, `Asset` path, fixed and dynamic `Array`, nested `Struct`. `TypeDesc` describes full types on the host; `PropertyValue` holds any value; scenes store text, lists and maps.
  - Flags: `REPLICATED`, `REP_NOTIFY`, `SAVE_GAME`, `TRANSIENT`, `EDIT_READ_ONLY`, `HIDDEN`. Metadata: range, step, tooltip, category, quantization (min, max, bits), notify function. The inspector uses them.
  - `AckeeString` and `AckeeArray` buffers come from the engine's allocator (`string_assign`, `array_resize`), so either side writes and the other frees. SDK wrappers: C++ `ackee::String` / `ackee::Array<T>` / `ackee::AssetPath`, Rust `ackee::AString` / `ackee::AArray<T>` / `ackee::AssetPath`. The derives (`Enum`, `Struct`) live in `ackee_macros`.
- [x] **ABI extension tables** ([ADR 0011](adr/0011-abi-extension-tables.md))
  - [x] ABI 1.3: `AckeeModuleDesc` gains a trailing `ext` pointer, read only when `abi_minor >= 3`. `AckeeModuleExt` and the per-component `AckeeComponentExt` table carry their own sizes, and the host reads only what fits. The first entry is `on_fixed_tick`. Both SDKs build the tables from the same registration as the V1 arrays.
  - [x] ABI 1.4: `AckeeModuleExt` gains enum and struct tables; `AckeeComponentExt` gains field extensions, functions and events; `AckeeFieldExt`, parallel to `fields[]`, holds flags, type detail and metadata. Every table records its entry size. (`REP_NOTIFY` names a component function instead of a separate `on_rep_notify` callback.)
- [x] **Function and event registry**
  - `AckeeFunctionInfo { name, flags, params, return_type, invoke }`. Flags: `PURE`, `GRAPH_CALLABLE`, `RPC_SERVER`, `RPC_CLIENT`, `RPC_MULTICAST`, `RELIABLE`.
  - `AckeeEventInfo`; `AckeeValue` (a tagged union) for arguments and results.
  - API: `call_function(entity, component, function, args)`, `event_emit(entity, event, args)`, `component_get_field` and `component_set_field`. `ScriptHost::call_function`, `subscribe` and `take_events` on the engine side.
  - Host natives (find entity, globals, spawn prefab, raycast, sound, status, log) use the same descriptors in `ackee_script_host/src/natives.rs`, so graphs and RPCs see one registry.
  - Rust SDK: `#[ackee::functions] impl T { #[function(graph)] fn open(&mut self, ctx: &mut Context, speed: f32) -> bool }`, `#[event(opened(speed: f32))]` and `#[property(replicated, notify = on_health, range(0.0, 100.0))]`.
  - C++ SDK: `ACKEE_FUNCTIONS(ACKEE_FUNCTION(open, ackee::graph, ackee::params("speed")))` with thunks generated from the member-function-pointer type, `ACKEE_EVENTS(ACKEE_EVENT(opened, ackee::param<float>("speed")))`, and `ACKEE_PROPERTY(float, health, ackee::replicated, ackee::notify("on_health"), ackee::range(0, 100))`.
- [x] **Engine components reflected** ([ADR 0013](adr/0013-engine-reflection-and-scene-ids.md))
  - `ackee_reflect::Reflect` with `#[derive(Reflect)]`; the scene descriptions derive it, and the inspector draws them generically (mesh and collider shapes keep custom editors).
  - An `EngineComponents` resource: `Transform`, `Name`, `Camera`, `Camera2d`, `DirectionalLight`, `Sprite`, `ParticleEmitter`, `Animator`, and read-only `RigidBody`, `Collider`, `CharacterController`. `component_get_field` / `component_set_field` reach them from both languages. (`MeshRenderer` and `SkinnedMeshRenderer` hold GPU handles and aren't reflected.)
  - Decided against storing engine components by type name in scene files: the typed sections stay, and reflection gives tools uniform access (ADR 0013).
- [x] **Stable identity:** `SceneId(u64)` and an `EntityMap` resource. `EntityDesc::id` is authored (the editor assigns ids on open, create and duplicate); other entities get runtime ids that saves keep. Entity references in scenes and saves serialize as scene ids, including forward references. Prefab-internal entities get runtime ids for now instead of `hash(instance id, prefab-local id)`.
- [x] **ECS** (`crates/ackee_ecs`, [ADR 0010](adr/0010-ecs-filters-change-ticks-commands.md))
  - `With<T>` and `Without<T>` query filters.
  - Per-column change ticks with `Changed<T>` and `Added<T>`.
  - A `CommandQueue`, and a world queue applied at stage boundaries.
  - Non-Send resources, needed for wgpu and audio on wasm.
  - Miri still passes.
- [x] **Schedule** (`crates/ackee_engine/src/schedule.rs`, [ADR 0008](adr/0008-schedule-and-fixed-update.md))
  - Stages: `PreUpdate`, `FixedUpdate` (0–8 runs per frame from the `FixedTime` resource), `Update`, `PostUpdate`; rendering follows. Labelled systems with before/after ordering. Still single-threaded.
  - `FixedTime` counts ticks. Physics and the new script `on_fixed_tick` run in `FixedUpdate`; `on_tick` stays variable-rate. Animation sampling moves to `FixedUpdate` with ragdolls in Phase 8.
  - Render interpolation: opt-in `Interpolated` entities record their transform before each fixed step, and rendering blends by `FixedTime::alpha()`.
- [x] **Binary serialization** (`crates/ackee_reflect/src/binary.rs`): `BitWriter` / `BitReader`, ranged-float and smallest-three quaternion quantizers, varints, and reflected value encoding with a schema hash.
- [ ] **Physics foundations** ([ADR 0014](adr/0014-physics-snapshots-and-determinism.md))
  - [x] `Physics::snapshot()` and `restore()`, covering rapier state, the Ackee entity maps, the fixed-step accumulator and simulated transforms; `Physics::world_hash()`.
  - [x] A `deterministic` cargo feature (physics, engine, player) that enables `rapier3d/enhanced-determinism`. `[physics] deterministic` in `ackee.toml` makes `ackee run` and `ackee package` require a player built with it.
  - [x] `ackee_physics` builds for wasm32, with and without `deterministic` (`scripts/ci-local.sh wasm-check`).
- [x] **Render graph and tiers** (`crates/ackee_render/src/graph.rs`, [ADR 0015](adr/0015-render-graph-and-tiers.md))
  - Passes declare the textures they read and write; the graph validates the data flow against insertion order, culls passes without visible results, and pools transient textures across frames. (Buffers aren't graph resources yet.)
  - The existing shadow, forward, post-processing (bloom and tonemap) and UI passes are graph passes; output is byte-identical to before the port.
  - `RenderCaps` selects `Tier::Full` or `Tier::Downlevel`; `ACKEE_RENDER_TIER=downlevel` or `Renderer::set_tier` forces Downlevel on desktop for testing.
  - A WGSL preprocessor (`#include`, `#define`, `#ifdef TIER_FULL`) and shader hot reload from disk in dev builds, keeping the old pipelines when an edit fails to validate.
  - `docs/ARCHITECTURE.md` §10 and ADR 0003 updated.
- [x] **Platform readiness**
  - `ackee_core::time` and the profiler use `web-time` instead of `std::time::Instant`.
  - The winit runner creates the renderer asynchronously: it polls the creation future from the event loop (spinning the loop while it's pending) and starts the app when it's ready; `pollster` stays only in headless, editor, test and CLI code.
  - `read_texture_async` / `Renderer::read_pixels_async` return a `Readback` future that never blocks; `read_texture` is the blocking helper for tests and tools.
- [ ] **CI** (GitHub Actions is off for this repository; local equivalents in `scripts/ci-local.sh`)
  - [ ] A `macos-14` job: Rust tests, headless Metal rendering, spinner and demo parity with Apple Clang. (Needs a Mac.)
  - [x] A `wasm-check` job: `scripts/ci-local.sh wasm-check` runs `cargo check --target wasm32-unknown-unknown` for core, ecs, reflect, scene, physics (also deterministic), render, asset and vfs (without the disk fallback). Passes.
  - [x] The Linux C++ matrix from the old workflow (GCC 13, GCC 14 and Clang 18 × C++20/23/26, modules where supported): `scripts/ci-local.sh cpp-sdk-linux` through WSL. Passes.
  - [ ] A cross-platform determinism job comparing world-hash artifacts from Windows, Linux and macOS. `scripts/ci-local.sh determinism` writes `target/ci-local/determinism-hash.txt` for that comparison; only Windows has produced one.

**Done when:**
- [x] Demo and spinner parity (reports and screenshots) is unchanged after the render graph port, the new schedule and the scene format change. (All parity, editor and headless screenshots were byte-identical before and after the port.)
- [x] The frozen ABI 1.1 probe module still loads under host 1.4 (`test_modules/probe_abi_1_1`). New C++ and Rust probe modules use every v2 property type and give identical results through save/load, hot reload and inspector listing (`crates/ackee_script_host/tests/reflect_v2.rs`).
- [x] A function declared with `ACKEE_FUNCTION` and one declared with `#[function]` give identical results when the host calls them by name, and events emitted from either language reach host subscribers.
- [ ] Physics: snapshot at tick 300, restore, simulate to 600, and the world hash equals an uninterrupted run (done: `crates/ackee_physics/tests/determinism.rs`). With `deterministic` on, the hash after 3600 ticks matches on Windows, Linux and macOS (the reference hash is from Windows; Linux and macOS not yet run).
- [x] Rendered transforms of interpolated entities equal the blend of the previous and current fixed states (`crates/ackee_render/tests/headless.rs`).
- [ ] The `wasm-check` and macOS jobs are green. (`wasm-check` is green; macOS needs a Mac.)

**Risks:** string and array ownership across compilers; the parallel extension arrays falling out of sync; the render graph port changing byte-identical screenshots (keep golden images from before the port); rapier snapshot size (fine for rewinding small worlds; networking uses its own compact snapshots).

## Phase 7: Advanced rendering. Milestone: "Lights On"
- [x] **Vertex format and textures:** add tangents (vec4) and a second UV set; normal, occlusion/roughness/metallic and emissive maps; mipmaps and anisotropic samplers.
  - `MeshData` gains `tangents` and `uvs1`. Tangents come from MikkTSpace (`bevy_mikktspace`): generated at glTF import when the file has none, for the procedural shapes, and at upload for hand-built meshes. `MaterialData` imports every glTF map with its UV set, and the metallic, roughness, emissive, normal-scale and occlusion-strength factors. Cooked models are now version 2 (tangents, second UV set, maps).
  - `MaterialDesc` binds five maps as `MaterialTexture { texture, uv_set }`. Missing maps bind white or flat-normal 1×1 textures, and a uniform flag skips normal mapping, so untextured surfaces render byte-identically to before (checked against the headless images from before the change; only the new anisotropic filtering changes textured surfaces). Occlusion darkens only ambient light.
  - `Renderer::upload_texture_with(image, TextureOptions)` chooses sRGB or linear storage and a CPU-built mip chain (`ImageData::mip_chain`: an integer 2×2 box filter that averages sRGB in linear light, identical on every platform and tier). `upload_texture` stays single-level for sprites and UI. The material sampler is trilinear with 16× anisotropy, which wgpu clamps where unsupported. Both tiers render the same.
  - Scenes name maps with `normal_map`, `metallic_roughness_map`, `occlusion_map` and `emissive_map`; the glTF file's maps fill in the rest. The game plugin caches and hot-reloads material textures per color space.
  - Tests: `crates/ackee_asset` (mip chains, tangents, glTF maps and UV sets, cooked round trip), `crates/ackee_render/tests/headless.rs` (normal, occlusion and emissive maps, the second UV set, mipmapped minification) and `crates/ackee_engine/tests/materials.rs` (scene maps).
- [x] **Cooked textures:** Phase 5 packs store PNGs. Following ADR 0006's rule for expensive assets, `ackee cook` adds a versioned cooked texture form: full mip chain, BC7 for color, BC5 for normals, and an RGBA8 fallback. The cooked model format gains tangents.
  - `ackee_asset::CookedTexture` (`ACKTEXTR` version 1): the mip chain from Phase 7a, encoded per level with the pure-Rust `block_compression` crate. The usage decides the encoding: BC7 for base color, emissive, metallic-roughness and occlusion maps, BC5 for normal maps, and RGBA8 for textures that are also sprites or mix normal and other uses, sizes that aren't multiples of 4, or `[cook] compress_textures = false` in `ackee.toml`.
  - `ackee cook` gathers usages from the startup scene, the prefabs and each glTF material. It stores material textures as cooked textures under their original names, and cooked models (version 3) carry cooked images. Sprite-only and UI images stay PNG.
  - Loading: `load_texture` returns `TextureData::Cooked` for cooked files, and `load_image` decodes their first level. The renderer requests `TEXTURE_COMPRESSION_BC` when the adapter has it (`RenderCaps::compressed_textures`) and uploads BC levels as they are; otherwise it decodes them to RGBA8 on the CPU. `Renderer::set_compressed_textures(false)` tests that path. Normal maps read only X and Y and rebuild Z, so BC5 and RGB normal maps shade alike.
  - Tests: BC7/BC5 error bounds on every level, determinism, texture and model round trips (`ackee_asset`); compressed, CPU-decoded and uncompressed cooked textures, and BC5 against RGB normal maps (`headless.rs`); the demo cooked both ways, with uncompressed textures rendering byte-identically to the loose files and BC textures within a mean error of 1.5 (`crates/ackee_engine/tests/package.rs`).
- [x] **Material assets:** `*.material.ron` files with lit, unlit, masked and transparent templates. One bind group per material asset instead of one per entity.
  - `ackee_scene::format::MaterialDesc` gains `asset` (a material file that replaces the inline fields), `template` (`Lit`, `Unlit`, `Masked`, `Transparent`), `alpha_cutoff`, `double_sided`, `normal_scale` and `occlusion_strength`; `MaterialDesc::load` reads material files (which can't name another file). The demo's pickups share `materials/gold.material.ron`.
  - Renderer: 16 forward pipelines (template × static/skinned × double-sided) with `fs_main`, `fs_unlit` and `fs_masked` entry points instead of per-feature defines, and four shadow pipelines (opaque and masked × static/skinned), sharing `common/material.wgsl`. Opaque draws are sorted by pipeline (stably, so existing scenes draw in the same order and render byte-identically), transparent ones back to front after them. Masked materials alpha-test in the shadow pass. `Renderer::update_material` rebuilds a material in place.
  - The game plugin shares one GPU material per material file, or per equal inline material, on the same mesh source, counts its users and frees it with the last one, and hot-reloads material files. Without a scene material, glTF meshes use their file's material (factors, alpha mode, double-sidedness); glTF alpha modes are imported (cooked models version 4).
  - `ackee cook` packs material files as `material` entries, checks the files entities name and the textures material files name, and cooks those textures by usage. The editor's content browser shows material files, and double-clicking one assigns it to the selection.
  - Tests: material file parsing and compact saving (`ackee_scene`), alpha modes in glTF import (`ackee_asset`), unlit, masked (with shadows), sorted transparent and double-sided rendering (`headless.rs`), shared materials, freeing, material file hot reload and glTF materials (`crates/ackee_engine/tests/materials.rs`), and cook validation of material files (`package.rs`).
- [x] **GPU scene** (`crates/ackee_render/src/gpu_scene.rs`)
  - Per-object data in a storage buffer on Full, in 256-entry uniform chunks on Downlevel.
    - Done with 128-entry chunks: an object is two matrices (128 bytes), and 128 of them fill the 16 KiB uniform block WebGL2 guarantees. Vertex shaders read `objects[instance_index]` on both tiers; `set_tier` swaps the object buffers.
  - CPU frustum culling against mesh bounds.
    - `GpuMesh` keeps local bounds; forward draws are culled against the camera's frustum and shadow casters against the light's. Skinned meshes aren't culled, since they leave their bind-pose bounds.
  - Sort by pipeline, material and mesh, then draw instanced; indirect draws on Full.
    - Equal runs become one instanced draw; skinned meshes draw one at a time with their joint palette. Downlevel batches split at chunk boundaries. On Full, forward batches use `draw_indexed_indirect` when the device has `INDIRECT_FIRST_INSTANCE` (requested when available). Shadow batches ignore the material except for masked materials.
  - A sorted transparent pass.
    - Transparent draws follow the opaque ones, back to front (since Phase 7c).
  - `Renderer::stats()` reports visible, culled and shadow-casting meshes and draw calls. Tests (`crates/ackee_render/tests/gpu_scene.rs`): 300 cubes draw in one instanced call on Full and in three chunked calls on Downlevel with byte-identical frames, culled cubes don't change the frame, alternating materials make two batches and one shadow batch, and casters outside the light's frustum are skipped. The existing headless images are byte-identical.
- [x] **Lights:** `PointLight` (lumens, range), `SpotLight` (candela, inner and outer cone), several `DirectionalLight`s with one casting shadows.
  - Units: the renderer's light unit is the kilolux (`DirectionalLight::intensity`, so existing scenes keep their look); lumens become candela over 4π, and candela divide by 1000. Point and spot lights use inverse-square falloff with a smooth window to `range`; spot lights use a smooth cone between the inner and outer angles.
  - Up to four directional lights; the main one (the first with `shadows`, else the first) casts the shadow and gives the ambient light. Point and spot lights are culled by their range against the view frustum and, since clustered shading, shaded from the fragment's cluster. `RenderStats::local_lights` counts them.
  - Scene format `point_light` and `spot_light` (angles in degrees), reflected engine components `PointLight` and `SpotLight` for gameplay code, editor inspector sections, Add Component entries, Create presets placed above the placement point, and light markers.
  - Tests: `crates/ackee_render/tests/lights.rs` checks the units on screen (0.4 kilolux on 50% grey reads 0.2, doubling the distance quarters it, nothing past the range, a spot cone's center value and edge), that two directional lights add up, that ambient light comes from the shadowed light, that out-of-view lights are skipped, and that Full and Downlevel render identically; `engine_components.rs` spawns lights from a scene and edits them by reflection. Existing headless images are byte-identical.
- [x] **Clustered forward shading** (`crates/ackee_render/src/clustered/`, [ADR 0017](adr/0017-clustered-forward-shading.md))
  - A 16×9×24 grid of view-frustum cells (froxels) with exponential depth slices.
  - Buffers: `lights`, `cluster_ranges` (offset and count per cell) and `cluster_indices`.
  - **Full:** compute passes `cluster_bounds` (rebuilt when the projection changes) and `light_cull`. Budget: 4096 visible lights, 128 per cluster.
  - **Downlevel:** CPU binning in `clustered/cpu.rs` (light spheres and cones against froxel planes), uploaded as integer data textures read with `textureLoad`. Budget: 256 lights, 32 per cluster.
  - Both tiers get the same CPU-computed inputs (view-space `CullLight`s, tile corner rays and slice depths), and the compute shaders mirror `cpu.rs` operation for operation. Spot lights add a cone test against each cluster's bounding sphere. Over budget, the lights nearest the camera are kept. The render graph gained declared (non-texture) resources so the compute passes are ordered before the forward pass. `Renderer::light_clusters_cpu` and `light_clusters_gpu` expose the last frame's lists.
  - Tests: `crates/ackee_render/tests/clustered.rs` (1500 seeded point and spot lights: GPU and CPU lists equal in all 3456 clusters; Full and Downlevel frames at SSIM ≥ 0.98; each tier keeps its budget), unit tests for the grid and binning, and the Phase 7e light tests passing through the clusters on both tiers. Existing headless images are byte-identical.
- [x] **Shadows:** cascaded shadow maps (4 cascades on Full, 2 on Downlevel) in a depth array, sphere-fit and texel-snapped, with blending between cascades. Spot and point shadows in a shadow atlas (8 on Full, 2 on Downlevel).
  - `crates/ackee_render/src/shadows.rs`: practical splits up to 80 m (`SHADOW_DISTANCE`), each cascade an orthographic projection around its slice's bounding sphere (radius rounded to 1/16 m, center snapped to 2048² texels, casters reached 60 m towards the light). The shader picks the cascade by view depth, blends into the next over the last tenth, fades out past the last, and offsets samples along the normal by a texel with slope-scaled depth bias.
  - Spot and point shadows share a 512² depth array with six layers per light (a spot light uses one, a point light one per cube face, picked in the shader by the major axis), so the "atlas" is an array: 48 layers on Full, 12 on Downlevel. `PointLight::shadows` / `SpotLight::shadows` (and `shadows` in the scene format and reflection) opt in; the nearest shadowed lights get the layers.
  - Every shadow view renders in its own depth pass with its own culled casters (masked materials alpha-tested), matrices at dynamic offsets. `RenderStats` gains `shadow_cascades` and `local_shadows`.
  - Tests: `crates/ackee_render/tests/shadows.rs` (a cube's shadow shows 8, 40 and 72 m away and not at 120 m, with the tier's cascade count; spot shadows; point shadows behind cubes on three sides; the tier's shadowed-light budget), unit tests for splits, slice coverage, texel snapping and face directions. Existing shadow, masked-shadow and GPU-scene tests pass; demo parity is unchanged between C++ and Rust.
- [x] **Image-based lighting:** HDR skybox cooked from equirectangular to cubemap, GGX prefiltered specular (5 mips), a BRDF lookup table, L2 spherical-harmonic irradiance. All of it is cooked, so it works on both tiers.
  - `crates/ackee_asset/src/environment.rs`: an equirectangular `.hdr` becomes a 256² skybox cube, a 128² specular cube prefiltered for GGX (roughness 0 to 1 over 5 mips, importance-sampled with Hammersley points and filtered importance sampling) and L2 spherical-harmonic irradiance (divided by π). The split-sum BRDF lookup table is computed once per process (64², `Rgba16Float`). Everything runs on the CPU with fixed sample sequences, so results are deterministic.
  - Cooking stores `.hdr` files as cooked environments (`ACKENVMP`), and the startup scene's sky must exist. Loose `.hdr` files are cooked when they load.
  - Scenes name the sky in `environment` (`skybox`, `sky_intensity`); the editor's Settings have the fields. `Renderer::set_environment` and `set_environment_intensity` set it directly.
  - The forward shader replaces the hemisphere ambient term with diffuse irradiance and prefiltered specular (with the roughness-aware Fresnel term), times occlusion. The skybox is a fullscreen triangle at the far plane, drawn after opaque and before transparent geometry. Cube maps are `Rgba16Float` on both tiers, so Full and Downlevel frames match.
  - Tests: `crates/ackee_render/tests/environment.rs` (the sky lights a scene without lights and scales with intensity; the skybox shows the right way up behind geometry; a mirror floor reflects the correct half of the sky; Full and Downlevel frames agree; removing the environment restores the frame byte for byte), `crates/ackee_engine/tests/sky.rs` (scenes load, dim and remove their sky), a cooking test (`package.rs`), and unit tests for sampling, cube faces, SH, the BRDF table and the cooked format. Scenes without a sky are unchanged, and C++ and Rust parity still matches.
- [x] **Baked GI** ([ADR 0018](adr/0018-baked-gi-and-ibl.md))
  - A `LightProbeVolume` component: a probe grid storing L1 spherical harmonics plus mean distance, kept in 3D textures so it works on WebGL2.
  - `crates/ackee_bake`: a CPU path tracer with a BVH, using rayon and fixed seeds so bakes are deterministic. Run from the editor's Bake button or `ackee bake`.
  - Shading falls back from the probe volume to IBL to the hemisphere ambient term.
  - The component is `light_probes` in the scene format (size, spacing, samples, bounces, file). Each probe stores L1 SH irradiance / π, the mean distance to the surrounding geometry and a validity flag (probes inside geometry are ignored). Files are `ACKPROBE` (`ackee_asset::probes`, `load_light_probes`).
  - `crates/ackee_bake`: a binned-SAH BVH, `scene::gather` (triangles with material base color and emissive, lights in the renderer's units, the environment or hemisphere sky), and a tracer with next-event estimation and cosine-weighted bounces. It runs in parallel with rayon, and each probe is seeded from its index, so bakes don't depend on the thread count.
  - `ackee bake [project] [--scene]` writes each volume's file. Project > Bake Lighting in the editor bakes the unsaved document in the background and reloads the probes. Cooking checks and packs `.probes` files; a scene naming an unbaked file fails to cook.
  - On both tiers the volume is one `Rgba16Float` 3D texture (four texels per probe) read with `textureLoad`. The shader blends the 8 corner probes by trilinear weight, a wrap term toward the normal, the mean distance and validity, and fades to the environment or hemisphere light half a cell outside. Specular comes from the environment or hemisphere, dimmed where the probes see less light than the sky.
  - Tests: `crates/ackee_bake/tests/bake.rs` (an open sky matches the hemisphere term, a closed room keeps the sky out, probes inside solids are invalid, a red wall bleeds red, glowing surfaces and point lights match the renderer's formulas, bakes are equal on 1 and 4 threads, scene files gather transforms and materials), BVH queries against brute force, `crates/ackee_render/tests/probes.rs` (probes light surfaces inside the volume and fall back outside, invalid probes are ignored, tiers agree, removing the volume restores the frame byte for byte), `crates/ackee_engine/tests/light_probes.rs` (a scene's volume loads after baking and lights the shadow beside a red wall with red bounce light, cooks, and unloads with the scene), an `ackee bake` CLI test and an editor bake test. Scenes without probes are unchanged.
- [x] **Screen-space and anti-aliasing:** half-resolution GTAO on Full and a reduced SSAO on Downlevel. TAA with a Halton jitter, motion vectors (from interpolation state and the previous skinning pose) and a YCoCg history clamp. FXAA as an alternative.
  - `crates/ackee_render/src/screen_space.rs`: when ambient occlusion or TAA is on, a depth and motion pre-pass draws opaque and masked geometry into a depth buffer, an `R32Float` copy of its depth (WebGL2 can't read depth textures texel by texel; on GPUs that can't render to 32-bit float textures, such as llvmpipe's GLES context, the depth is packed into 24 bits of an `Rgba8Unorm` target instead, see `RenderCaps::float_render_targets`) and `Rg16Float` motion vectors. Previous positions come from last frame's rendered (interpolated) model matrices and joint palettes, kept per entity. Scenes with both off skip all of it and render byte-identically.
  - Ambient occlusion runs at half resolution with a depth-aware 5×5 blur and darkens only ambient light (probes, IBL or hemisphere), not direct light or transparent surfaces. Full: GTAO with 2 slices × 4 steps per side, horizons projected onto the slice plane and samples snapped to depth texels. Downlevel: a 6-sample SSAO.
  - TAA jitters the forward pass along an 8-point Halton (2, 3) sequence, reprojects history through the nearest surface's motion vector (camera motion for the sky), clips it to the 3×3 neighborhood in YCoCg and blends 90% history in a luma-tonemapped space. Both tiers resolve the same way.
  - FXAA (3.11 quality style) runs on the tonemapped image before the UI.
  - Scenes set `ambient_occlusion: Some((radius, intensity))` and `anti_aliasing: None | Fxaa | Taa` in `environment`; the editor's Settings have the fields. `PostSettings` gains `ambient_occlusion` and `anti_aliasing`.
  - Tests: `crates/ackee_render/tests/screen_space.rs` (AO darkens the crease under a cube but not open ground, on both tiers, and leaves direct-light-only frames byte-identical; FXAA raises the count of edge pixels and keeps flat areas; TAA converges to smooth edges, repeats exactly on a second renderer, follows a moving cube, a panning camera and a skinned animation without ghosting), a scene-format round trip and an engine test that scenes turn the effects on and off. The new passes run on Vulkan, D3D12 and GL.
- [x] **GPU particles** (the Phase 5 open item): the seeded CPU emitters from Phase 5 gain a compute simulation path on Full, with the same scene format. Downlevel keeps CPU simulation and draws with instancing. Particles receive clustered lighting when their material asks for it.
  - Particle motion is now a closed form of birth state and age (gravity, and drag as exponential slowdown: `v' = g - drag * v`), so particles are placed without stepping. The CPU keeps what gameplay and replays depend on (seeded emission, ages, lifetimes, `is_finished`) and no longer integrates positions.
  - **Full:** `particles.wgsl`, a compute pass over every live particle's birth state (uploaded in draw order), writes position, size and color into the instance buffer the billboard pipelines draw. `RenderStats` gains `particles` and `gpu_particles`.
  - **Downlevel:** `ParticleEmitter::instances` computes the same instances on the CPU, drawn instanced as before.
  - `lit: true` on an emitter shades its billboards like spheres with the main light and its shadow, the other directional lights, the cluster's point and spot lights, and the probe, environment or hemisphere ambient light (`lit_particles.wgsl`, both tiers). The lighting declarations moved from `forward.wgsl` into `common/lighting.wgsl`, which both shaders include.
  - Tests: `crates/ackee_render/tests/particles.rs` (compute and CPU particles render the same frame within 2 levels, 100 000 particles simulate on the GPU and re-render identically, lit smoke turns red beside a red lamp on both tiers while unlit smoke stays grey), unit tests for the motion model (terminal speed, short-step agreement with Euler steps, no-drag parabola). Existing sample frames change only where particles with gravity or drag move slightly differently; C++ and Rust parity still matches.
- [x] **GPU profiling:** timestamp queries per graph pass, when the adapter supports them. They appear as GPU scopes next to the CPU scopes in the existing editor Profiler tab and the player's `--profile` Chrome traces. wgpu `PipelineCache` on Vulkan.
  - `crates/ackee_render/src/gpu_timing.rs`: with the profiler recording and `TIMESTAMP_QUERY_INSIDE_ENCODERS` on the device, the render graph (`RenderGraph::execute_timed`, `PassTimer`) brackets every pass with two timestamps. The queries resolve into a readback buffer mapped after submit; a later frame reads it without waiting and adds `GPU <pass>` scopes to the frame that was rendered (`profile::record_gpu_scopes`), placed from the submit time. At most 64 passes a frame and 8 readbacks in flight; nothing is recorded while profiling is off. `Renderer::gpu_timing_supported` reports availability.
  - `ackee_core::profile` gains `GPU_THREAD` (GPU scopes are their own track in Chrome traces), `now` and `current_frame`. The editor's Profiler tab shows the last frame's CPU scopes and, below them, the newest frame's GPU passes.
  - `crates/ackee_render/src/pipeline_cache.rs`: on devices with `PIPELINE_CACHE` (Vulkan) and a directory set with `set_pipeline_cache_directory`, the renderer loads `wgpu::util::pipeline_cache_key`'s file, builds every pipeline through the cache, and saves it (atomically) with `Renderer::save_pipeline_cache` and on drop. The player keeps one cache per game title and the editor its own, under the per-user cache directory (`ackee_project::launcher::user_cache_dir`).
  - Tests: `crates/ackee_render/tests/profiling.rs` (shadow, forward and post-processing passes get nonzero GPU timings attached to the rendered frame, on Vulkan and D3D12; a pipeline cache file is written on drop and the next renderer starts from it, on Vulkan), and a profiler unit test for late GPU scopes and their trace track.
- [x] **Editor:** light range and cone gizmos, probe-volume bounds and a Bake button, and debug views (albedo, normals, cluster heat map, cascades, overdraw).
  - `ackee_editor_core::gizmos`: world-space lines for a selected point light (three circles at its range), spot light (outer cone to its range with four edges, inner cone circle) and light probe volume (its box), plus where the volume's probes sit (as `ackee bake` places them). The scene view draws them over the selection; Project > Bake Lighting came with Phase 7i.
  - `Renderer::set_debug_view(DebugView)`: `Albedo`, `Normals`, `LightClusters` (lights per cluster, blue through green to red at 16, white beyond), `Cascades` (red, green, blue, yellow per main-light cascade over the surface's brightness) and `Overdraw` (additive, no depth test). The forward shader branches on the frame uniform; overdraw has its own pipelines. Debug views skip bloom, exposure and tonemapping so their colors are exact, on both tiers. The editor's toolbar picks one for the view.
  - Tests: `crates/ackee_render/tests/debug_views.rs` (exact albedo and normal colors, back to a byte-identical lit frame; a crowd of lights turns the cluster view red on both tiers and empty clusters stay blue; the floor crosses at least three cascade tints; overlapping geometry is brighter in the overdraw view), gizmo geometry unit tests and an editor test for lights, spot cones and probe volumes in a scene.
- [x] **Sample:** `samples/lights_rust`, `samples/lights_cpp`, `samples/lights_assets`. A "night market" with 500 point and spot lights driven by a `Flicker` gameplay component, a baked probe volume and IBL.
  - 20 stalls, each with a shadowed spot lamp over its counter, and 480 paper lanterns (point lights, as three colored prefabs) on strings over the aisle, lit by a moon and an HDR night sky (`sky/night.hdr`), with a baked probe volume (`lighting/market.probes`, 9×3×33 probes), ambient occlusion and TAA. `tools/generate_market.py` writes the scene and the sky.
  - `Flicker` reads the entity's `PointLight` or `SpotLight` intensity through reflection when play begins and sets it every tick from seeded value noise; `CameraOrbit` circles the camera. The C++ and Rust versions use the same integer hash and float steps, so screenshots and reports match byte for byte, dynamic and packaged (`samples/parity.toml`).
  - On the Downlevel tier the 256 lanterns nearest the camera light the scene (at most 32 per cluster, which the lantern strings exceed near the camera); the rest still glow.
  - Running it through llvmpipe found that llvmpipe's GLES context can't render to `R32Float`, which the screen-space pre-pass used for its depth copy. `RenderCaps::float_render_targets` now detects this, and the pre-pass then packs depth into 24 bits of an `Rgba8Unorm` target (`common/depth.wgsl`, `DEPTH_PACKED`). `Renderer::set_float_render_targets(false)` forces the fallback, and `tests/screen_space.rs` checks that ambient occlusion and TAA match the float path on both tiers (Vulkan, D3D12 and GL).
  - `crates/ackee_render/examples/many_lights.rs` measures frame times with many visible lights (`docs/perf.md`), and `scripts/downlevel-gl.sh` renders the sample on llvmpipe.

**Done when:**
- [x] The lights sample passes the parity test (report and screenshots) in CI. (`ackee parity` in `scripts/ci-local.sh parity`: dynamic and packaged runs match.)
- [x] `crates/ackee_render/tests/clustered.rs`: CPU-binned and compute-culled cluster lists match exactly for a fixed scene. Full and Downlevel images agree within SSIM 0.98.
- [x] The Downlevel tier renders the lights sample in CI through wgpu's GL backend (Mesa llvmpipe on Linux). (`scripts/ci-local.sh downlevel-gl`, through WSL on Windows: C++ and Rust render identically on llvmpipe.)
- [x] 1000 visible lights at 1080p run at 60 fps or better on the reference RTX 4070 (measured by hand and recorded in `docs/perf.md`). (2.2 ms a frame on Vulkan, 2.8 ms on D3D12.)
- [x] Baking the same scene twice produces the same file hash, and the demo's shadowed test area receives measurable indirect light. (`crates/ackee_cli/tests/cli.rs` bakes twice and compares the file's bytes; `crates/ackee_bake/tests/bake.rs` finds no direct light on the floor in the shadow of the demo's platform, yet bounced sunlight of about 15% of the direct sunlight on open floor, most of it from the sunlit floor beyond the shadow.)

**Risks:** WebGL2 uniform-block size limits and float render targets (`EXT_color_buffer_float`); shader permutations multiplying (keep defines per tier, not per feature); keeping TAA deterministic; slow software GPUs in CI (render tests use 640×360).

## Phase 8: Advanced physics and ragdolls. Milestone: "Ragdoll Playground" ← *done*
This phase stays on rapier3d and extends `crates/ackee_physics`, which today has no joints, one collider per body and three shapes.

**Builds on Phase 5:** skeletal animation: `Skeleton`, `JointPose`, `AnimationClip` in `crates/ackee_asset/src/animation.rs`, and `Animator` / `SkinnedMeshRenderer` in `crates/ackee_render`, with at most 64 joints.

- [x] **Animator extensions needed by ragdolls** (`crates/ackee_render/src/animation.rs`)
  - Expose the sampled local pose (`&[JointPose]`) before it becomes skinning matrices.
  - Layered playback with per-joint masks and weights, used for partial ragdolls and upper-body hit reactions.
  - A pose-override hook: per joint, replace or blend the sampled pose with an external one before the palette is built.
  - Joint lookup by name (`Skeleton::joint_index` already exists).
  - Sample animation in `FixedUpdate` when a ragdoll is attached, so poses line up with physics ticks.
  - **Layers:** `Animator` holds a stack of layers (the base first), each with its clip, its cross-fade, a weight and an optional `JointMask` (`ackee_asset::animation`, per-joint weights with `all`, `none`, `subtree(skeleton, root)` and `Skeleton::is_below`). `play` drives the base layer; `add_layer`, `play_layer`, `stop_layer`, `set_layer_weight`, `set_layer_mask`, `layer_current`, `layer_time` and `layer_finished` the others. Sampling starts from the rest pose and blends each layer over it by `weight × mask[joint]`.
  - **Poses and overrides:** `advance(delta)` and `sample()` are separate steps; `pose()` is the sampled local pose, `override_joint(joint, pose, blend)` / `clear_override(s)` put `PoseOverride`s over it, `final_pose()` applies them and `palette()` builds the skinning matrices from that. `update(delta)` still does all three. `skeleton()` and `joint_index(name)` are on the animator.
  - **Fixed-step sampling:** `Animator::fixed_step`. `update_animations_fixed` (game schedule label `animation fixed`, fixed update after scripts and before physics) advances and samples those animators once per step; `update_animations` (frame update) skips them but builds every animator's palette.
  - **Tests:** `crates/ackee_render/src/animation.rs`: a masked half-weight layer nods the head and not the root, full weight replaces, no mask reaches the root, a stopped layer contributes nothing, and a base-layer weight blends from rest; overrides replace or blend the final pose and palette while `pose()` stays the animation, survive updates and clear; frame updates skip fixed-step animators and fixed updates only touch them. `crates/ackee_engine/tests/animation.rs`: with two fixed steps a frame, a fixed-step animator's pose seen between the animation and physics systems is `tick × step` while a frame animator's lags a frame. `crates/ackee_asset`: masks follow the hierarchy.

### Physics
- [x] **Colliders**
  - Compound bodies built from child entities with `Collider` components (uses the Phase 6 hierarchy), with local offsets.
  - New shapes: `Cylinder`, `Cone`, `RoundCuboid`, `ConvexHull { mesh }` (hull built at cook time), `TriMesh { mesh }` (static by default), `HeightField` (used by Phase 12).
  - Physics materials in `*.physmat.ron`: friction, restitution, combine rules, density.
  - **Compound bodies:** a `Collider` with no `RigidBody` of its own, below an entity with a `RigidBody`, joins the nearest such ancestor's body at its offset (rotation and translation; sizes stay absolute). Moving the child moves its collider, and despawning it removes its mass. Contacts and ray hits name the child. `Physics::body_entity`, `mass` and `center_of_mass` answer for children too, and snapshots include the attached colliders. A body entity needs no collider of its own.
  - **Shapes:** `ShapeDesc` gains `Cylinder`, `Cone`, `RoundCuboid`, `ConvexHull { mesh }`, `TriMesh { mesh }` and `HeightField { size, rows, columns, heights }`. Mesh shapes use the model's first primitive (as `MeshDesc::Gltf` does), scaled by the entity's world scale.
  - **Mesh loading:** the game plugin loads the geometry into a `ColliderMesh` component, cached per file in a `PhysicsAssetCache` that works without a renderer. Physics waits for that component. The cooker computes each `ConvexHull` model's hull once (`ackee_physics::convex_hull`) and stores it as `<model>.hull` (`ACKHULL`); packaged games load it instead of the model. Invalid shapes (out-of-range triangles, wrong height counts, flat hulls) are skipped with one warning instead of panicking in parry.
  - **Physics materials:** `PhysicsMaterialDesc` files, named by `ColliderDesc::material` and applied when the entity spawns. `CombineRule` (`Average`, `Min`, `Multiply`, `Max`) maps to rapier's rules, and each collider has its own `friction_combine` and `restitution_combine`. The cooker parses the files and checks that the colliders' materials and meshes exist.
  - **Editor:** the collider inspector edits every shape: a model field for mesh shapes, the size of height fields, a physics material file, and the combine rules. Picking covers the new shapes, and the content browser shows physics materials. Handles and gizmos come with the editor item below.
  - **Tests:**
    - `crates/ackee_physics/tests/colliders.rs`:
      - A compound body's mass, center of mass, landing and contacts; rays through children; moving and removing children.
      - Primitive shapes resting at their heights; height-field rows and columns under raycasts.
      - Mesh shapes waiting for geometry, scaled with the entity; broken meshes skipped.
      - Restitution and friction combine rules.
    - `crates/ackee_engine/tests/colliders.rs`: a scene with a triangle-mesh floor, a convex-hull rock, a physics material and a compound cart settles the same from loose files and from a cooked pack (with its `.hull`). A missing material fails the cook.
    - Plus scene format, cooked hull and asset-classification unit tests. Existing samples, parity and the determinism reference hash are unchanged.
- [x] **Collision layers:** 32 named layers and a filter matrix in `ackee.toml` `[physics.layers]`, mapped to rapier `InteractionGroups`. `Collider.layer`, layer masks on every query, and a matrix editor in project settings.
  - **Table:** `ackee_physics::CollisionLayers` holds the names (`default` first) and a symmetric collides-with table, built from `names` and `ignore` pairs. It rejects duplicates, empty names, unknown layers in `ignore` and more than 32 layers, and gives back `ignored_pairs`, `mask(&[names])` and `collision_mask(layer)`.
  - **Colliders:** `ColliderDesc::layer` (default `default`) sets rapier collision groups: membership is the layer bit, the filter is the layer's row. Unknown names fall back to `default` with a warning. `Physics::set_collision_layers` regroups existing colliders.
  - **Queries:** `raycast_layers` and `overlapping_layers` take a `LayerMask`. The mask is checked against collider membership only, so even a layer that collides with nothing can be hit. `raycast` and `overlapping` are the all-layer versions, and character controllers use their own collider's groups.
  - **Project and runtime:**
    - `[physics.layers]` in `ackee.toml` (`PhysicsLayersSection`) is saved by `update_settings`.
    - `ackee run` passes `--project ackee.toml` to the player, and `ackee package` copies the layers into `game.toml` (`LauncherPhysics`).
    - `GamePlugin::physics_layers` installs them; the player rejects an invalid table.
  - **Editor:**
    - Project Settings has a layer list (add, rename, remove) and a collides-with matrix, applied live through `Editor::set_collision_layers` and saved with the other settings.
    - The collider inspector has a layer menu.
    - Play mode uses the project's layers.
  - **Tests:**
    - `crates/ackee_physics/tests/layers_ccd.rs`: table validation and round trips (32 layers included); debris through debris, players through pickups, ghosts through the floor, and unknown layers on `default`, with no contact events for ignored pairs; ray and sensor masks; regrouping live; a character walking through an ignored wall but not another.
    - `crates/ackee_editor_core/tests/editor.rs`: layers applied to play mode, saved to `ackee.toml` and read back.
    - `crates/ackee_cli/tests/cli.rs`: `ackee run` of a new project whose ghost falls through the floor in the player, and an invalid table failing the run.
    - Manifest and launcher round trips.
- [x] **Joints:** a `Joint` component on body B with `other: Entity`, local anchor frames on both bodies, and `solver: Impulse | Multibody`.
  - Types: `Fixed`, `Revolute { axis, limits }`, `Prismatic { axis, limits }`, `Distance` / `Rope`, `Spherical { swing1, swing2, twist }` (cone-twist approximated with per-axis limits), and `Generic` with each axis `Locked`, `Limited` or `Free`.
  - Motors per axis: target position or velocity, stiffness, damping, maximum force, and a force-based or acceleration-based model.
  - `break_force` emits a `JointBroken` event.
  - Impulse joints are the default. Multibody (reduced-coordinate) joints are opt-in for stiff chains and must form a tree.
  - **Description and component:** `JointDesc` in scenes (`other` by scene id, `kind`, `anchor`, optional `other_anchor`, `axis`, `motors`, `break_force`, `solver`, `collide_connected`; degrees and meters). `ackee_physics::Joint { desc, other: Option<Entity> }` is the component; the game plugin adds it from scenes, and physics resolves the scene id once the other entity exists.
  - **Frames:** both frames are fixed from the bodies' current poses, with the frame's X axis along `axis`, so joints start at 0. Joints to the world use a shared fixed anchor body, and a collider-only child's joint acts on its owner's body (a second joint for the same body).
  - **Solving:** every kind is a rapier `GenericJoint`: distance and rope couple the linear axes, spherical limits swing about Y and Z and twist about X, and motors map to rapier's force- or acceleration-based models. Multibody joints that would close a loop are refused with a warning.
  - **Breaking:** after each step, an impulse joint whose linear force (last-substep impulse over the substep length) passes `break_force` is removed and reported in `Physics::broken_joints()`. It stays broken while its component exists.
  - **Queries:** `joint_position(entity, axis)`, `joint_anchor_distance`, `joint_swing`, `has_joint`, `set_joint_motor_target`. Also `set_solver_iterations` and `body_pose`.
  - **Fixed in passing:** write-back now goes parents first, so a dynamic body parented to another dynamic body is written at its simulated pose. It used to follow hash-map order, which could leave a child offset by its parent's movement.
  - **Editor:** a Joint section in the inspector: other entity (drag from the hierarchy, or the world), kind and limits, generic axes, anchors and axis, break force, solver, collide connected, motors.
  - **Tests:**
    - `crates/ackee_physics/tests/joints.rs` (11 tests): locked axes and limits held for 600 ticks after an initial push (1 mm and 1°) for a fixed weld, a revolute pendulum, a prismatic slider, rope and distance joints, a spherical joint with twist, and a generic joint with free, limited and locked axes.
    - Also in `joints.rs`: a cantilevered impulse chain within 1 mm at 16 solver iterations; a velocity motor at 90°/s within 2%, a position motor at 60° within 1°, a force-model piston at 0.75 m within 1 mm, and retargeting.
    - Also in `joints.rs`: a weak joint breaking once while a strong one holds; a 10-link multibody chain staying within 1 mm and refusing a loop; snapshots, despawns and scene-id lookup.
    - `crates/ackee_engine/tests/joints.rs`: a four-plank bridge from a scene file, with joints naming entities spawned later and a second joint on a child.
    - `crates/ackee_physics/tests/simulation.rs`: nested bodies written at their simulated poses. This test fails with the old order.
    - Plus scene format round trips.
- [x] **Dynamics:** continuous collision detection (CCD, including soft CCD), forces and torques, impulses at a point, angular velocity, gravity scale, locked axes, dominance groups, sleep control.
  - **Scene settings:** `RigidBodyDesc` gains `gravity_scale`, `ccd`, `soft_ccd`, `lock_translation` and `lock_rotation` (`AxisLocks`), `dominance`, `can_sleep` and `start_asleep`. They're left out of saved scenes at their defaults, and the editor shows them through reflection.
  - **API:** `Physics::add_force`, `add_force_at_point` and `add_torque` act for the next fixed step (reset after every step). Also `apply_impulse_at_point`, `apply_torque_impulse`, `angular_velocity` / `set_angular_velocity`, `gravity_scale` / `set_gravity_scale`, `set_ccd`, `set_locked_axes`, `set_dominance`, `is_sleeping` / `set_sleeping`.
  - **Fixes for rapier behavior:**
    - Setters wake the body strongly. rapier's own setters only wake bodies already asleep, so a body about to fall asleep ignored a gravity change.
    - Velocity along locked axes is dropped when a body is made or relocked. rapier keeps integrating it, so a body with an initial spin still turned about a locked axis.
  - **Dominance:** rapier pushes the lower body out of the way, like a moving wall, rather than handing it the dominant body's speed. That's documented.
  - **Tests:**
    - `crates/ackee_physics/tests/dynamics.rs`: 10 N on 1 kg for a second reaching 10 m/s and 1 N·m spinning a cube at 6 rad/s, both stopping when no longer added; an off-center impulse giving 1 m/s and 3 rad/s; gravity scales of 2, 0 and -1; locked axes holding height and tilt while sliding and spinning, then unlocking; a dominant body keeping its speed; sleeping at rest, `can_sleep: false`, `start_asleep`, waking by impulse and forcing sleep.
    - `crates/ackee_physics/tests/layers_ccd.rs`: a 5 cm ball at 200 m/s stops at a 5 cm wall with CCD and with soft CCD. rapier's predictive contacts already stop this straight shot without CCD too, so the book no longer claims such a shot tunnels.
- [x] **Queries and events:** shape casts, point projection, contact manifolds, `ContactForceEvent` above a threshold, and collision begin/end events published through the Phase 6 event registry.
  - **Queries:** `Physics::shape_cast` (primitive shapes, with a rotation, a distance, an excluded entity and a layer mask, returning entity, distance, point, normal and started-inside), `project_point` (solid or hollow, within a distance, masked) and `contacts(entity)` (other entity, the normal toward it, points with separation and impulse, total impulse).
  - **Force events:** `ColliderDesc::force_event_threshold` turns on rapier contact force events, gathered into `Physics::force_events()`: both entities, total force and its magnitude sum, the strongest force and its direction, and whether this step crossed the threshold.
  - **Publishing:** after each fixed step, the game plugin publishes the step's events through `ScriptHost::publish` (component `physics`), on both entities: `CollisionBegin` / `CollisionEnd`, `TriggerEnter` / `TriggerExit`, `ContactForce(other, magnitude, force)` and `JointBroken(other)`. Subscribers and `take_events` see them like gameplay events, in play mode as well.
  - **Editor:** the collider inspector sets the force threshold.
  - **Tests:**
    - `crates/ackee_physics/tests/queries.rs`: a ball cast onto a floor through a sensor at 9.5 m; a shelf in the way unless masked out; a range limit; a rotated plank reaching a wall 1 m early; starting inside; hull shapes refused. Point projection outside, inside (solid and hollow) and masked. A resting cube's four contact points at the floor with separations under 1 cm, impulses adding up to its weight over a step, and the same contact from the floor's side, gone when lifted. Force events for a hard landing (started, over 100 N) but not for resting under the threshold, and for resting above a 5 N one.
    - `crates/ackee_engine/tests/physics_events.rs`: through the game schedule, a crate falling through a trigger zone onto a floor produces exactly one TriggerEnter and TriggerExit each way, one CollisionBegin each way, no CollisionEnd, a ContactForce over 50 N with opposite forces on the two sides, and a lamp's weak joint breaking once.
- [x] **Debug drawing:** rapier's `DebugRenderPipeline` feeds a `DebugLines` render-graph pass, toggled in the editor and the player.
  - **Renderer:** `Renderer::draw_debug_lines(lines)` queues `DebugLine { from, to, color, on_top }` for the next frame. The "debug lines" graph pass runs after post-processing and before the UI, onto the output with the scene depth attached read-only. Two line-list pipelines, depth-tested and always on top, work the same on both tiers. `RenderStats::debug_lines` counts them, and the shader hot-reloads with the others.
  - **Physics:** `Physics::debug_lines(PhysicsDebugMode)` runs rapier's debug render pipeline (the `debug-render` feature) for colliders, body axes, joints, contacts and bounding boxes. HSLA colors are converted to linear RGBA, and the anchor body for world joints is left out.
  - **Engine:** the `PhysicsDebugDraw` resource (`enabled`, `mode`, `on_top`) and `draw_physics_debug`, called from a PostUpdate game system.
  - **Player:** `--physics-debug`, and F3 to toggle.
  - **Editor:** a Physics toggle in the toolbar that includes contacts. While editing it syncs physics with the scene without simulating, so colliders show where the scene puts them.
  - **Tests:**
    - `crates/ackee_render/tests/debug_lines.rs`: on both tiers and on Vulkan, D3D12 and GL, an on-top red line shows across a cube, a depth-tested green line behind it is hidden by the cube but visible beside it, the stats count 2, and the next frame is byte-identical to one without lines.
    - `crates/ackee_physics/tests/debug_draw.rs`: a ball's outline lies on its sphere, a box's on its edges, and fixed and dynamic colors differ. Bounding boxes, axes (three per body, none for the world anchor), rope joint lines reaching the anchor, and resting contacts.
    - `crates/ackee_engine/tests/physics_debug.rs`: lines reach the renderer only while enabled, for one frame.
    - A unit test for the color conversion.
- [x] **Editor:** joint anchor and limit gizmos (arcs and cones), collider shape handles, "simulate selection".
  - **Gizmos** (`ackee_editor_core::gizmos`, drawn by the scene view for the selection): collider outlines for every primitive shape (`GizmoShape::Collider`); a joint's anchor cross and axis (`JointAnchor`) and its limits (`JointLimit`): a revolute arc between its limits (a full circle unlimited), a prismatic travel segment with end ticks, distance and rope circles, a spherical joint's two swing arcs, cone rim and twist arc, and a generic joint's limited axes.
  - **Collider handles:** the toolbar's Collider toggle makes the scale tool resize the selection's collider shape (`gizmos::scale_shape`: boxes by axis, balls by the largest ratio, capsules, cylinders and cones along and across their axis) as merged undo steps.
  - **Simulate selection:** `Editor::simulate_selection(seconds)` spawns the resolved document into a scratch world with physics (`ackee_editor_core::sandbox`), keeps rigid bodies only on the selected entities, runs the steps and writes the selection's new transforms as one undo step (a toolbar button runs two seconds). Primitive colliders only.
  - **Tests:** `crates/ackee_editor_core/tests/physics_tools.rs`: a crate's 12 box edges around it, a capsule's outline, a door's four anchor lines at its hinge and a quarter arc whose ends are 90° apart, the floor's outline; simulating a selected crate drops it onto the floor (y ≈ 0.5, no drift) while an unselected ball stays 3 m up, with undo, redo, the document changed, and nothing to move when resting. Unit tests for every shape's outline, joint kinds and scale handles.
- [x] **ABI 1.5:** `physics_add_force`, `physics_add_torque`, `physics_apply_impulse_at_point`, `get/set_angular_velocity`, `shape_cast`, `joint_set_motor_target`, `joint_get_position`, and layer-mask versions of raycast and overlap.
  - **Functions appended to `AckeeApi`:** `physics_add_force`, `physics_add_force_at_point`, `physics_add_torque`, `physics_apply_impulse_at_point`, `physics_apply_torque_impulse`, `angular_velocity_get` / `angular_velocity_set`, `physics_layer_mask(name)` (a named layer's bit; OR them for a mask, `ACKEE_LAYERS_ALL` for every layer), `raycast_layers`, `overlaps_layers`, `shape_cast` (an `AckeeShape`: ball, cuboid, capsule, cylinder, cone or round cuboid, with a rotation, an excluded entity and a mask, into an `AckeeShapeHit` with `started_inside`), `joint_get_position` and `joint_set_motor_target` (`ACKEE_JOINT_AXIS_*`, meters or radians). The header is regenerated, and the 1.1 `raycast` and `overlaps` share the new masked implementations.
  - **SDKs:** `Context` / `Component` gain the same names, plus `layer_mask(names)` and `overlaps_layers` / `overlaps_of`; `LayerMask` (`ALL`, `|`), `Shape`, `ShapeHit` and `JointAxis` types in both languages, exported from the C++ module too.
  - **Tests:**
    - `crates/ackee_script_host/tests/common/mod.rs` `check_thruster`, run for `probe_rust.Thruster` and both C++ standards of `CppThruster`: against a real physics world, 10 N and 1 N·m every fixed tick reach 10 m/s and 6 rad/s in a second; an off-center 2 N·s impulse gives 2 m/s and -6 rad/s, a 1 N·m·s torque impulse 6 rad/s, and a set angular velocity reads back; the `ghost` layer's bit, a ray hitting a ghost wall at 2.5 m and, masked to `default`, the wall behind it at 5.5 m; a ball cast down onto the floor stopping after 2.75 m; a sensor zone holding two bodies, one on `debris`; and a door's velocity motor retargeted to 1 rad/s turning between 0.8 and 1 rad in a second.
    - `sdk/cpp/tests/sdk_behavior.cpp`: every new wrapper against the fake engine (shape and axis constants, masks, failure paths).
    - Unit tests for the shape and axis conversions.

### Ragdolls (`crates/ackee_ragdoll`)
- [x] **Ragdoll asset** `*.ragdoll.ron`. For each bone: collision shape (capsule, box or sphere), offset, share of total mass, the joint to its parent bone with swing and twist limits, and drive strength.
  - `ackee_ragdoll::RagdollAsset` (`total_mass`, `bones`: `bone`, `shape`, `offset`, `rotation` in degrees, `mass_share`, `joint: Some((swing1, swing2, twist))`, `drive`), parsed, saved, validated against a skeleton (one root, known joints, positive shapes and shares) and cooked (`CookKind::Ragdoll`; scenes' `ragdoll.asset` references are checked). The editor's content browser knows the kind.
- [x] **Auto-generation:** capsules sized from bone lengths and skin-weight bounds, plus humanoid joint-limit presets matched by bone name (Mixamo, Unreal and VRM naming).
  - `ackee_ragdoll::generate(skeleton, mesh, options)`: `HumanoidBone::from_name` recognises Mixamo, Unreal, VRM and Blender names (side prefixes and suffixes, `mixamorig:` and `J_Bip_` prefixes); each humanoid bone gets a capsule from its joint to the child continuing its chain (head a sphere, hips/spine/chest boxes), sized from the vertices skinned mostly to it, with role mass shares, limits and drives. Skeletons without humanoid names get a capsule per joint.
- [x] **Runtime component** `Ragdoll { asset, mode, blend, strength, bone_mask }`.
  - Ragdoll bodies are internal to the component, not entities.
  - Each collider's `user_data` encodes the entity and bone, so raycasts and contacts report which bone was hit.
  - `Physics` gains bone bodies (`add_bone`, `add_bone_joint`, `remove_bones`, poses, velocities, inertia, kinematic switching, targets, impulses, torques, joint error), a contact filter dropping same-entity pairs, `RayHit::bone` and `ShapeHit::bone`, and bone bodies in snapshots, `clear` and the world hash. Scenes add the component with `ragdoll: Some((asset, mode, strength, balance, total_mass, get_up_*_clip))` next to a skinned mesh; the game plugin loads or generates the asset when the entity spawns.
- [x] **Modes**
  - `Kinematic`: each fixed tick the animation pose becomes kinematic body targets, so bodies carry the right velocity for later hand-off.
  - `Dynamic`: a full ragdoll that starts from those velocities, used for deaths and knockdowns.
  - `Powered` (active ragdoll): joint motors act as PD controllers that track the animation's local bone rotations, scaled by `strength`, with an optional balance spring on the root.
  - `Partial { root_bone }`: powered or dynamic only below a bone, for upper-body hit reactions while the legs keep animating.
  - The motors are explicit PD torques per principal inertia axis (stiffness 400, damping 40 at full drive), on the bone alone: a real motor's reaction torque on the parent made branching chains unstable at 60 Hz. `set_mode(mode, blend_seconds)` blends the visible pose; `apply_impulse(bone, impulse, point)` queues a hit for the next step.
- [x] **Getting up:** choose the face-down or face-up clip from the pelvis orientation, move the entity root to the pelvis's ground position, then blend the local pose from the ragdoll to the animation over a set time.
  - `Ragdoll::get_up(seconds)`: at the next read-back the root bone's front picks the clip, the entity moves to the root bone's ground position (the lowest bone point) facing where the head points, the clip starts, and the blend runs to 0 with the bodies kinematic and following the blended pose. The overrides are cleared at the end, so the pose is exactly the animation's.
- [x] **Frame order:** in `FixedUpdate`, sample animation → drive the ragdoll → step physics → read ragdoll bodies back into the local pose. In `PostUpdate`, blend poses → build skinning matrices.
  - Game schedule labels `ragdoll drive` (after `animation fixed`, before `physics`) and `ragdoll read-back` (after `physics`); a ragdoll sets its animator's `fixed_step`. The read-back writes overrides top down (each bone relative to its skeleton parent's final pose), so joints without bodies keep animating under their parent bone; the frame update's palette build blends them in.
- [x] **ABI (part of 1.4):** `ragdoll_set_mode(entity, mode, blend_seconds)`, `ragdoll_apply_impulse(entity, bone, impulse, point)`, `ragdoll_set_strength`, `ragdoll_get_bone_transform`, with wrappers in both SDKs.
  - Shipped as **ABI 1.6** (1.4 was reflection v2 and 1.5 the physics set): `ragdoll_set_mode` (with the partial root bone by name), `ragdoll_get_state` (`AckeeRagdollState`: mode, bone count, blend, getting up), `ragdoll_apply_impulse`, `ragdoll_set_strength` (strength and balance), `ragdoll_get_bone_transform`, `ragdoll_bone_index`, `ragdoll_get_up` and `raycast_bone` (a masked raycast that also reports the bone hit). Wrapped by `Context` and `Component` with `RagdollMode`, `RagdollState` and `BoneHit` types; the C++ module exports them.
  - **Tests:** `check_puppet` in the script host's tests, run for `probe_rust.Puppet` and `CppPuppet` in C++20 and C++23 against a real ragdoll: bone count and names, a refused unknown root bone and bone number, knocking the doll over with an impulse on the head, the hips' height before and after, a ray naming the doll and a bone, the dynamic state at full blend, and a get-up that reports kinematic and getting up, then finishes. `sdk/cpp/tests/sdk_behavior.cpp` covers every wrapper against the fake engine.
- [x] **Editor:** a ragdoll panel with a skeleton view, a Generate button, shape and limit gizmos, and a sandbox simulation preview, all with undo.
  - `ackee_editor_core::ragdoll`: `Editor::model_of` loads a skinned entity's glTF for its skeleton (cached); `skeleton_view` lists joints parents first with depth and the bone on each; `ragdoll_asset` is the file or a generated asset; `generate_ragdoll` writes `<model>.ragdoll.ron` next to the model and names it in the entity as one undo step (`Edit::File` plus the entity edit); `edit_ragdoll` / `edit_ragdoll_merged` change the file with undo after validating against the skeleton; `ragdoll_lines` outlines the bones and limits at the rest pose (or the live pose in play); `ragdoll_preview` simulates the ragdoll loose in the sandbox and returns bone poses (`ragdoll_preview_lines` for the view).
  - **UI:** the inspector's Ragdoll section (component settings, Generate and Preview buttons, the skeleton view, and every bone's shape, offset, rotation, mass share, drive and limits edited in the file); the scene view draws the bones, limits and the running preview; Ragdoll in the add-component menu.
- [x] **Networking** (wired up in Phase 9)
  - Cosmetic by default: a multicast RPC carries the trigger (bone and impulse), clients simulate locally, and the root converges to the server's root.
  - Ragdolls that matter to gameplay replicate the root plus a compressed pose (smallest-three per bone at 10 Hz).
  - The design is written down in the book's ragdoll chapter; the runtime already exposes what the two modes send (`set_mode`, `apply_impulse`, `bone_transform`) and apply (animator overrides). Phase 9 adds the RPC and replication.
- [x] **Sample:** `samples/ragdoll_playground_rust`, `samples/ragdoll_playground_cpp`, `samples/ragdoll_playground_assets`. Shoot spheres at powered ragdolls (partial hit reactions), knockdown and get-up, a rope bridge made of revolute joints, a motorised prismatic elevator, and a CCD bullet gallery.
  - `Shooter` on the camera aims with sines and cosines (bit-identical in both languages), spawns `prefabs/ball.ron` and gives it its speed the next frame, and reacts to what the shot will hit through `raycast_bone` (partial mode from the spine plus an impulse on the bone); `Dummy` handles knockdowns, automatic and requested get-ups and the return to powered mode from the ragdoll state; `Elevator` retargets a prismatic motor every period; `Cannon` fires 6 cm bullets at 200 m/s at a 4 cm screen and counts any that pass (`tunneled`). The demo robot gets `GetUpFront` and `GetUpBack` clips (the asset generator writes it for both samples), and get-ups place models centered on their hips above the ground. `GameReport` hashes every named ragdoll's bone poses.

**Done when:**
- [x] `crates/ackee_physics/tests/joints.rs`: every joint type stays within its limits (1° / 1 mm) after 600 ticks, motors reach their targets and break events fire. (Limits are measured from 2 s on, after each test's initial push; long impulse chains need more solver iterations or the multibody solver to stay within 1 mm.)
- [x] `crates/ackee_physics/tests/layers_ccd.rs`: the filter matrix is respected, and with CCD on a 5 cm ball at 200 m/s does not pass through a 5 cm wall.
- [x] `crates/ackee_ragdoll/tests/`:
  - An auto-generated ragdoll lies at rest for 600 ticks with no NaNs and joint error under the threshold.
  - Switching from kinematic to dynamic preserves linear momentum within 5%.
  - Powered mode tracks the animation pose with mean error under 5°.
  - Get-up ends exactly on the animation pose.
  - Snapshot and restore mid-fall re-simulates identically in deterministic mode.
  - `crates/ackee_ragdoll/tests/ragdoll.rs` on a hand-built Blender-named humanoid with generated bodies: resting 600 ticks with joint error under 1 cm, finite poses, no bone through the floor and a ray from the hips naming the entity and bone 0; walking kinematically at 1 m/s then dynamic, momentum within 5% (and equal to mass × 1 m/s); powered from rest toward raised arms and a turned head, mean error under 5° after 3 s; partial from the spine leaves the legs kinematic; a knocked-over ragdoll getting up in 0.5 s moves the entity under the hips onto the ground, plays the clip for its facing, clears every override and ends exactly on the animation with kinematic bodies; a snapshot mid-fall restored and re-simulated gives the same world hash and final pose (the same code path the deterministic feature hardens). `crates/ackee_engine/tests/ragdoll.rs` (GPU): the demo robot's scene entry generates 11 bones and falls when it starts dynamic.
- [x] ragdoll_playground passes the parity test (report with a bone-pose hash, plus screenshots) in CI on Windows and Linux, and report parity on macOS. (Windows in local CI: `samples/parity.toml` lists it with a replay, 300 frames and packaging, so `ackee parity` compares screenshots and reports of both languages, dynamic and packaged, and the engine's parity test simulates 480 frames headless. Linux and macOS runners haven't run it yet, like the other samples.)
- [x] Ragdoll authoring (generate, edit, undo, save) is covered by `crates/ackee_editor_core/tests/ragdoll.rs`.
  - On the demo robot: the skeleton view (11 joints, depths, bones), generation writing `models/robot.ragdoll.ron` and naming it (undo removes the file and the reference, redo restores), a bone edit written and undone with a refused invalid edit changing nothing, bone and limit gizmos around the robot, a loose preview falling onto the floor without moving the entity (and standing after one step), and mode and strength saved and reopened.

**Risks:** rapier has no native cone-twist limit (approximated per axis); tuning motors and solver iterations for stable powered ragdolls; the performance budget (16 ragdolls × 16 bodies at 60 Hz); multibody joints can't form loops.

## Phase 9: Networking and replication. Milestone: "Net Arena" ← *current*
Server-authoritative client/server, with snapshot deltas, prediction for the local player and interpolation for everything else.

- [x] **Transport** (`crates/ackee_net/src/transport/`)
  - A narrow `Transport` trait with `Unreliable`, `UnreliableSequenced`, `ReliableOrdered` and `ReliableUnordered` channels.
  - Native: UDP with connect tokens and encryption, in the style of netcode.io. The first implementation wraps renet2 (evaluated in a spike first; a custom implementation is the fallback). 1200-byte MTU with fragmentation.
  - A `loopback` transport for tests and play-in-editor, and `ConditionedTransport { latency, jitter, loss, duplicate, reorder }`.
  - Browser transports (WebTransport, WebSocket) come in Phase 11.
  - **Shipped** (ADR 0019): `Transport` is one object-safe trait (`update(delta)`, `flush`, `poll_event`, `state`, `peers`, `send(peer, channel, bytes)`, `receive`, `disconnect`, `stats`) with `PeerId` (clients from 1; `PeerId::SERVER` is 0) and `Channel`; messages are capped at 64 KiB (`MAX_MESSAGE_BYTES`) and packets at 1200 bytes of payload, 1400 on the wire. renet2 0.16 (spike: builds on Rust 1.89; its core builds on wasm32) provides the channels behind a private module; the sequenced channel is a 4-byte sequence over its unreliable one. `LoopbackHub` gives one server and any number of clients per process, each link with `NetworkConditions { latency, jitter, loss, duplicate, reorder }` applied by a seeded, deterministic `Conditioner` on the receiver's clock (a reordered packet is delayed an extra 50 ms). `transport::udp` (feature `udp`, off for the web): `UdpServer` / `UdpClient` over renet2_netcode with `PrivateKey`, `connect_token` / `TokenParams` (client id, addresses, expiry, timeout, 256 bytes of user data) and byte round-trips for tokens, insecure servers for development, and `ConditionedSocket` for real sockets under simulated conditions.
  - **Tests:** `crates/ackee_net/tests/transport.rs` (loopback): ids and events, every channel both ways, the sequenced channel dropping overtaken messages under reordering while the plain channel keeps them, 500 reliable messages in order under 150 ms / 20 ms / 30% loss plus duplicates and reordering, a 20 KB message sliced and rebuilt under loss, the size cap, latency measured in ticks, conditions changed live, identical runs from one seed, client- and server-side disconnects, a dropped server and a dropped-before-accept client, stats measuring the round trip, and a boxed transport. `tests/udp.rs` (real sockets): two secure clients with tokens (one from the server, one from a matchmaker with user data) exchanging on every channel plus a 30 KB message, disconnects both ways, an insecure server, a wrong protocol id timing out, a token from another key refused, and conditioned sockets keeping 200 reliable messages in order while losing unreliable ones.
- [x] **Simulation model:** 60 Hz server ticks, 30 Hz snapshots (configurable in `ackee.toml` `[net]`). Roles: `Standalone`, `DedicatedServer`, `ListenServer`, `Client`. The protocol version and replication-schema hash are checked on connect.
  - **Shipped** (ADR 0020): `[net]` (`tick_rate`, `snapshot_rate`, `port`, `max_clients`) is parsed and validated by `ackee_project::NetSection` and reaches the engine as `ackee_net::NetConfig`, which the game plugin installs as a resource and uses to set the fixed step (the player passes it from `--project`). `NetRole` is a resource (`Standalone` by default) with `is_server`, `is_client`, `has_authority` and names for settings. `ackee_net::session`: `NetServer` and `NetClient` over any transport run the handshake on the reliable ordered channel (hello with `PROTOCOL_VERSION` and the schema hash; welcome with the client id, tick and rates; refusals for another protocol or schema, a full server, a bad hello, or none within 5 s, delivered before the drop), count ticks (`advance_tick`) and report `SessionEvent::{Joined, Left, Refused}`; after the handshake the channels are free for the layers above.
  - **Tests:** `crates/ackee_net/tests/session.rs`: two clients joining with the tick and rates, a third told the advanced tick, leaving from either side, schema and protocol refusals on both sides with the connections ending quietly, a full server refusing until a seat frees, silent and babbling raw clients dropped, the channels staying free after joining, and a vanished server ending the attempt. `ackee_project`: the section's defaults, values and validation errors.
- [x] **Identity:** the server allocates `NetId(u32)`. Level entities derive their `NetId` from `SceneId`, so they need no spawn message. A `NetEntityMap` resource; entity references travel as `NetId`.
  - **Shipped:** `ackee_net::ids`: `NetId::derived(scene_id)` for authored ids (below 2³¹; the editor assigns small sequential ones), `NetEntityMap` (`entity`, `allocate` from `ALLOCATED_IDS_START` = 2³¹, `reserve`, `insert`, `remove`), `assign_net_id` and the `assign_net_ids` system (game schedule label `net ids`, after engine requests) which hands out ids in scene id order so a client that loaded the same scene allocates the same ones; a duplicate authored id falls back to allocation with a warning. `crates/ackee_engine/tests/net.rs`: derived and allocated ids from an inline scene, the map resolving them, the same ids on a second load, and the game plugin assigning them while installing `NetRole`, `NetConfig` and the fixed step from `[net]`.
- [x] **`Replicated` component:** `owner` (`Server` or `Client(id)`), `relevancy` (`Always`, `Distance(r)`, `OwnerOnly`), `priority`, `interpolate`, `predict` (`None` or `Owner`).
  - **Shipped:** `ackee_net::Replicated` with `Owner`, `Relevancy`, `Predict`, `from_desc` / `apply_desc` / `to_desc` and `is_owned_by`. Scenes and prefabs set it with a `replicated` section (`ackee_scene::format::ReplicatedDesc`: `relevancy`, `distance`, `priority`, `interpolate`, `predict`; the owner is runtime-only), the game plugin attaches it at spawn, the inspector edits it as a reflected section with an add-component entry, prefab overrides diff it, and it is registered as the reflected engine component `Replicated` (read and written by name from both languages). Covered by the engine's `net.rs` test (the section becoming the component, reading it by name, saving it back) and unit tests for the conversions.
- [x] **Replication registry** (`crates/ackee_net/src/registry.rs`)
  - Generated from reflection v2 fields flagged `REPLICATED`, using their quantization metadata. Field indices are stable (sorted by name).
  - Engine encoders: `Transform` (1 mm positions, smallest-three rotations), velocities, `CharacterController` state, `Animator` state (clip, time, cross-fade), ragdoll mode.
  - **Shipped** (ADR 0021): `ReplicationRegistry` holds components (name, `FieldDesc`s sorted by name, a `ReplicationSource` that reads and writes them on entities), sorted by name, with `read`, `write` (type-checked), `components_on`, `encode_field` / `decode_field` (`ackee_reflect::binary` with each field's quantization; entity references as `NetId`s at any depth through `map_entities`) and a `schema_hash` (FNV over names and the fields' `binary::schema_hash`). `ackee_engine::replication`: `engine_registry()` with `Transform` (23-bit positions within ±4096 m, smallest-three rotations, 12-bit scale), `Velocity` (entities with a `RigidBody`: 16-bit linear within ±256 m/s, 14-bit angular within ±64 rad/s, through `Physics`), `CharacterController` (`grounded`), `Animator` (`clip`, `time`, `fade` left of the cross-fade, `looping`, `playing`, `speed`; new `Animator::looping`, `cross_fade` and `set_time`; a client fades over `CLIENT_CROSS_FADE`) and `Ragdoll` (`mode`, `root_bone`, read-only `blend`); `build_registry(world)` adds every loaded gameplay type's `replicated` fields under its qualified name through the script host, and the game plugin installs it as a resource at startup. A transform encodes to 18 bytes.
  - **Tests:** registry unit tests (sorting, hash sensitivity to names, types, quantization and membership, round trips with entity mapping and quantization, nested references, error paths). `crates/ackee_engine/tests/replication.rs` with the probe module: the registry lists the five engine components and `probe_rust.Inventory` with only `mood` (notify `on_mood`), reads and writes it by index (an invalid enum value refused), transforms round trip within a millimetre and 0.9999 on the rotation dot product and write back, a running game's falling crate reports and takes velocities while a static floor has none, a controller's grounded state, a hand-built animator's playback (and an unknown clip refused), and ragdoll modes including partial with a root bone.
- [x] **Snapshots** (`crates/ackee_net/src/snapshot.rs`)
  - Relevancy per client from a spatial grid (32 m cells with hysteresis), then a priority accumulator that fills a per-packet byte budget.
  - Delta encoding against the last snapshot the client acknowledged: a 32-snapshot ring per client, per-field dirty bits, and one bit per unchanged entity.
  - Spawns and despawns go on the reliable channel, stamped with their tick.
  - **Shipped:** `Snapshotter` (server) and `SnapshotClient` (client) over the replication registry. Relevancy: `Always`, `OwnerOnly` for the owner, and `Distance` from the client's view (its owned entity's position) through a `SpatialGrid` of 32 m cells, with 8 m of hysteresis. Deltas against the last acknowledged tick (a 32-record ring each side; older than 64 ticks falls back to full): the baseline's entities in order as two bits each (unchanged, changed with per-field dirty flags, or gone), then new entities in full. A priority accumulator (each relevant changed entity gains its `priority` per snapshot, the highest go first, sent ones reset) fills a 1100-byte budget; deferred entities go as unchanged so the delta stays consistent. Acks (`encode_ack`) on the sequenced channel; `Spawn` (tick, id, owner, prefab, every replicated value) and `Despawn` on the reliable ordered channel; `wire` names every message kind. In the engine, `ackee_engine::netplay`: `start_server` / `start_client` / `stop` install a `ServerSession` or `ClientSession` (and the role); the game schedule's `net receive` (pre-update), `net tick` (fixed update, after physics) and `net send` (post-update) systems admit clients, send each dynamic entity's spawn to joiners, snapshot every `snapshot_rate` tick, and on clients apply spawns (instantiating the prefab under the server's id, from the new `PrefabSource` component the prefab request handler records), despawns and snapshots. Clients make the server's dynamic bodies kinematic (`RemoteBody`, restored on `stop`) so snapshots drive them; `Physics::set_body_kind` is new. `App::into_simulation` gives a `Simulation` stepped by hand for several worlds in one process.
  - **Tests:** `crates/ackee_net/src/snapshot.rs`: the grid, a full snapshot then a delta (one field, shorter, values carried), stale and unknown baselines and bad acks refused, relevancy by distance, owner and hysteresis with an entity going out of reach, a 600-entity change wave deferred by priority and delivered over later snapshots within the budget, and spawn, despawn and ack round trips. `crates/ackee_engine/tests/netplay.rs`: a server with a perfect client, a lossy one (150 ms, 20 ms jitter, 5% loss) and a late joiner: the perfect client holds exactly the server's transform for every snapshot tick it applied (a falling crate and a box spawned from a prefab at frame 30, despawned at 180), all three see the spawn and despawn, level entities line up by id, and everyone ends where the server did; a spawned box arrives with its prefab's components and values, and `stop` returns to standalone.
- [x] **Input**
  - An `InputCommand` per tick, built from `InputMap` actions and axes marked `network = true` plus view yaw and pitch.
  - Clients send their last 8 commands in every packet. The server keeps a 1–2 tick jitter buffer and repeats the last command if one is missing.
  - On the server, the script input API reads commands from the connection that owns the entity.
  - **Shipped:** the marking is a `networked: (actions: [..], axes: [..])` section of the input map (`NetworkedInputs`; existing maps stay valid), from which both sides derive an `InputSchema` (names sorted, at most 64 actions and 32 axes) whose hash is folded into the handshake's schema hash. `ackee_net::input`: `InputCommand` (tick, held and pressed bits, 8-bit axes, 16-bit yaw and pitch), `InputSender` (the last 8 consecutive commands, sent in every packet on the unreliable channel; the snapshot ack moved there too), `InputBuffer` (commands by tick; `advance(tick)` takes the client's command or repeats the last with presses cleared, counting hits and misses; `buffered` reports how far the newest command reaches), and `InputAck` (the server's tick and that figure, sent every frame). `LocalView { yaw, pitch }` is a resource the client puts into every command. In the engine, `net input` (fixed update, before scripts) builds the client's command for its clock tick and, on a server, picks each client's command for the tick about to run. The script host gained `EntityInputSource`: the input API asks it for the running script's entity first (the host now tracks the active entity), and `netplay`'s source answers with the owning client's command on a server, nothing for entities a client does not own, and falls back to the local input map otherwise (server-owned entities on a listen server, the client's own).
  - **Tests:** unit tests for the schema, command messages, the sender's history, the buffer's hits, misses and repeats, and the clock. `crates/ackee_engine/tests/net_input.rs` with a `Mover` probe component (moves by the `MoveRight` axis, counts `Jump` presses): a client holding D and tapping Space moves the server's entity it owns by about two metres in a second with exactly one jump, the server's other entity stays put, the view arrives, the client's copy follows, and its clock runs ahead; over a 100 ms, 30%-loss link the entity keeps moving (hits outnumber misses) and the client settles a few ticks ahead.
- [x] **Client prediction and reconciliation**
  - Predicted entities (the locally controlled `CharacterController`, and components whose `on_fixed_tick` is marked predicted) keep a per-tick history of replicated fields and body state.
  - When an authoritative snapshot for tick T arrives, it is compared with the history at T. On a mismatch the client restores T and re-simulates to the present with the stored commands (at most 16 ticks).
  - Visual correction is smoothed with a decaying offset.
  - Predicting other rigid bodies uses whole-world physics snapshot/restore and requires the deterministic mode.
  - **Shipped:** a client predicts the entities it owns that are marked `predict: Owner` (the `Replicated` component's flag; ownership now reaches clients through an `Ownership` message on join and on change). `ackee_net::prediction`: `PredictionHistory` (the predicted entities' replicated values after each tick, 64 ticks kept), `values_match` (per-field tolerances that absorb quantization: 2 cm, a quaternion dot of 0.9995), `Smoothing` (a translation and rotation offset with a 100 ms exponential decay) and `PredictionStats`. In the engine, `net tick` records the prediction after each fixed step; a snapshot's changes for predicted entities are compared with the record for its tick: on a mismatch (or with no record yet, counted as an adoption) the client writes the server's state, then re-simulates each tick since with the command it sent for it (`InputSender` keeps 32) by running `on_fixed_tick` for the predicted entities only (new `ScriptHost::fixed_update_entities`) and a physics step, at most 16 ticks, else it snaps; the difference between what was shown and the corrected state becomes a smoothing offset that the `net smooth` system fades through the entity's render transform (`GlobalTransform`, removed when done). Predicted bodies stay dynamic on the client (others are kinematic); `ClientSession::predict_world` keeps a physics snapshot per tick and restores it before re-simulating, so predicted bodies interact with the world as on the server (bit-exact across machines only with deterministic physics).
  - **Tests:** unit tests for the history, matching, smoothing and the ownership message. `crates/ackee_engine/tests/net_prediction.rs`: a client owning a `Mover` runs ahead of the server with every check agreeing; the server moving the entity a metre is noticed within a few frames, re-simulated in at most 16 ticks, hidden by an offset over half a metre that fades away, after which client and server agree up to the lead; a predicted ball stays dynamic on the client, agrees at rest, and after a server-side kick is corrected with the physics world restored and settles with the server's.
- [x] **Clock sync:** round-trip time and jitter estimates. The client runs ahead of the server by half the RTT plus the buffer, and speeds up or slows down by up to 5% to keep the server's command buffer on target.
  - **Shipped:** `ClientClock` starts at the welcome's tick plus half the transport's round-trip estimate plus a two-tick buffer, counts a tick per fixed step, and takes the server's `InputAck` as feedback: an error of a tick or two runs the client 5% faster or slower (the engine scales the fixed step), a bigger one (the first ack after joining, a hiccup) jumps by the deficit and then ignores acknowledgements until the jumped commands can have reached the server (the jump plus a four-tick margin), which keeps a lossy, jittery link from oscillating. Covered by the clock's unit test and the lossy-link test above.
- [x] **Interpolation:** remote entities are shown at `server_tick - delay` (2 snapshot intervals by default, adapting to jitter). Per-entity buffers with linear and spherical interpolation, extrapolation capped at 250 ms, and a teleport bit.
  - **Shipped:** `ackee_net::interpolation`: `Pose` (translation, rotation, scale), `PoseBuffer` (a remote entity's last 32 poses by server tick; `sample(at, max_extrapolation_ticks)` blends linearly for position and scale and spherically for rotation between the two poses around `at`, carries the last motion on past the newest for at most 250 ms, then holds, and says which of the four it did), and `RemoteClock` (the server's tick estimated from the newest snapshot and the time since, a smoothed measure of how far snapshots land from that estimate, and a delay of two snapshot intervals plus twice that jitter). The Transform encoder gained a `teleport` field, set by a new `Teleported` marker component that gameplay adds when it moves an entity somewhere it could not have travelled; a pose flagged that way clears the buffer, so the entity snaps instead of sliding, and the server clears the marks once a snapshot has carried them. In the engine, `net interpolate` (pre-update, after receiving) places every remote entity with `interpolate` set that the client does not predict at the render tick; snapshots feed their buffers instead of its transform, predicted and non-interpolated entities are untouched, and an entity that becomes predicted loses its buffer. `ClientSession::interpolation_stats` counts interpolated, extrapolated and held frames and teleports.
  - **Tests:** unit tests for blending, extrapolating, holding and the early case, the short way round for rotation, the bounded buffer, a teleport clearing it, and the clock's estimate, jitter and delay. `crates/ackee_engine/tests/net_interpolation.rs`: a listen server runs a `Mover` and two clients watch, one over a perfect link and one over a 150 ms, 20 ms-jitter, 5%-loss one. Both move in nearly every frame with no step over half a metre, trail the server by under a metre, and interpolate far more frames than they extrapolate or hold; the perfect client never moves backwards and the lossy one is pulled back at most 10 cm after a dropped snapshot. Moving the server's entity twenty metres with `Teleported` makes each client jump exactly once, counted as one teleport, and go on smoothly, and the mark is cleared on the server.
- [x] **RPCs:** built on the Phase 6 function registry. `RPC_SERVER` (only the owner may call it; validated and rate-limited), `RPC_CLIENT` (to the owning client), `RPC_MULTICAST` (to relevant clients), each reliable or unreliable.
  - **Shipped** (ADR 0022): `ackee_net::rpc`: `RpcKind`, `RpcSchema` (every RPC-flagged function of the loaded gameplay types, sorted by qualified component and function name, hashed into the handshake so builds with other RPCs do not connect), `RpcCall` (the `RPC` message: network id, 16-bit function index, arguments by parameter type with entity references as network ids; 1024 bytes at most, trailing bytes refused), `RateLimiter` (a token bucket, 20 calls a second with bursts of 40 by default) and `RpcStats`. The script host gained `FunctionRouter`: calls by name to an RPC-flagged function, from the engine (`ScriptHost::call_function`) or gameplay code (`call_function` in either language, including a component's own RPCs from its callbacks), ask it where they go (`CallRoute::Local`, `Remote`, `LocalAndRemote` or `Denied`, which surfaces as `ScriptError::CallDenied`); `invoke_function` runs a function without asking. `netplay`'s router sends a client's `server` RPCs on entities it owns to the server and refuses the rest; a server runs `server` RPCs, sends `client` RPCs to the owner (running them itself for its own entities) and runs `multicast` RPCs while sending them to every client the entity was relevant to in its last snapshot (new `Snapshotter::is_relevant`). Reliable calls use the reliable ordered channel (on a client they run in order with spawns, despawns and ownership changes), the others the unreliable one. A server checks each client's calls against its rate limit (`ServerSession::rpc_limit`), the schema, the kind and the entity's owner before running them; a client runs only `client` and `multicast` calls. Calls made while re-simulating predicted ticks are not sent again. Both sessions count sent, received, invoked, denied, rate-limited and rejected calls in `rpc_stats`.
  - **Tests:** unit tests for the schema's order, lookup and hash, round trips with entity references mapped between worlds, refused encodes (unknown function, wrong arguments, too large), truncated, padded, unknown and oversized messages, and the rate limiter. `crates/ackee_engine/tests/net_rpc.rs`, with RPCs on the probe `Mover`: a listen server and three clients (one over an 80 ms, 20%-loss link). The owner's reliable and unreliable `server` RPCs run on the server only, with an entity argument arriving as the server's entity; another client's calls and every client's `client` and `multicast` calls are refused where they are made; forged messages for someone else's entity and a `client` RPC sent to the server are rejected where they arrive; a `client` RPC reaches only the owner and runs on the server for its own entity; a `multicast` runs on the server and every client, but not for an entity out of every client's reach; a component sends its own RPC from `on_tick` through the SDK and is refused on a client that does not own it; ten reliable calls over the lossy link all arrive once and in order; a flood of 100 calls in one frame is cut to the burst of 40 and the allowance returns with time. Without a session the same calls run locally.
- [x] **Lag compensation:** 250 ms of hitbox pose history. Server-side hitscan rewinds to the tick the client was seeing.
  - **Shipped:** `ackee_net::lag::PoseHistory` keeps, per entity, its poses by server tick over the last 250 ms (15 ticks at 60 Hz, plus one sample to blend from), blends between ticks, clamps a requested tick into the history and never into the future, and forgets entities that stop being recorded. After every simulated tick the server records each replicated entity with a `RigidBody`; its colliders are its hitboxes. Clients now say what they were showing: `InputCommand::view_tick` (the interpolation render tick, as a 12-bit distance behind the command's tick in sixteenths) and `RpcCall::view_tick` on a client's calls, so the protocol version is now 2. `Physics::set_rewound_poses` makes ray casts (`raycast`, `raycast_layers` and every script raycast built on them) find the listed bodies at given poses, with each collider where it sits on its body, until `clear_rewound_poses`; the simulation and other queries are untouched. The server sets them for the duration of every client `server` RPC that carries a view tick, leaving the calling entity's own body in the present, so hitscan written in gameplay code in either language is compensated without asking. `netplay::raycast_as_seen_by(world, peer, ...)` does the same for engine code and input-driven shots from the command being simulated, and `view_tick_of` exposes the tick. `ServerSession::lag_stats` counts rewinds, clamped rewinds and the latest distance back. Ragdoll bone bodies are not rewound yet.
  - **Tests:** unit tests for the history (blending, the oldest kept sample, aging out, clamping, removal), view ticks in input messages (to a sixteenth, carried forward by repeats) and in RPC messages. `crates/ackee_physics/tests/simulation.rs`: a rewound, rotated body with a child collider is hit where the rewind put it and not where it is, the excluded shooter is never hit, and clearing brings the present back. `crates/ackee_engine/tests/net_lag.rs`: over a 60 ms link, a client fires a `server` RPC along the line of fire when its screen shows a target crossing it at 10 m/s. When the call runs the server has the target past the line, and a present-time ray misses. The call still hits the target's near face at 9.5 m, after rewinding between 6 and 14 ticks, and physics is back in the present afterwards. Input commands carry a view tick behind the server's. A forged call claiming a view from the start of the game is clamped to exactly 15 ticks, and misses the target, which a quarter second earlier was already off the line.
- [x] **ABI 1.6** (shipped as 1.7: Phase 8's ragdolls took 1.6)
  - `net_mode`, `net_is_server`, `net_has_authority(entity)`, `net_is_locally_controlled(entity)`, `net_owner(entity)`, `net_spawn(prefab, owner)`, `net_call_rpc(entity, component, function, args)`.
  - `ClientConnected` and `ClientDisconnected` events, and an `on_rep_notify(object, ctx, field)` callback.
  - Rust SDK: `#[function(rpc = server, reliable)] fn fire(...)`, called as `self.rpc_fire(ctx, ...)`.
  - C++ SDK: `ACKEE_RPC(Fire, ackee::server, ackee::reliable)`, called as `rpc(ctx, &Self::Fire, dir)`.
  - **Shipped:** `AckeeApi` gains `net_mode` (`ACKEE_NET_STANDALONE`, `_DEDICATED_SERVER`, `_LISTEN_SERVER`, `_CLIENT`), `net_is_server`, `net_local_client`, `net_has_authority`, `net_is_locally_controlled` (a client's own entities; on a listen server or standalone, the ones no client owns; nothing on a dedicated server), `net_owner` (a client id, `ACKEE_NET_SERVER`, or `ACKEE_NET_NO_OWNER`), `net_set_owner` (authority only; ownership then reaches clients as before), `net_spawn` (a prefab at a position with an owner, applied through a `SpawnOwner` marker when the prefab is instantiated) and `net_call_rpc`, which routes an RPC-flagged function like `call_function` does and, when the call runs on the object making it, returns `out_run_here` so the SDK runs it directly. The engine has no module-bound events, so the connection events are callbacks like `on_rep_notify`: `AckeeComponentExt` gains `on_rep_notify(object, ctx, field)`, `on_client_connected(object, ctx, client)` and `on_client_disconnected`. A server calls the connection callbacks on every object that has begun play when a client joins or leaves; a client, after snapshot or spawn data changes a property marked `notify`, runs the property's named notify function and then `on_rep_notify` (`ScriptHost::notify_replicated`), once per change. Joined clients get a `LocalClient` resource. Rust SDK: `NetMode`, `NetOwner` and the `Context::net_*` methods, the three `Behaviour` callbacks, `#[function(rpc = server)]` alongside the bare kinds, and an `rpc_<name>(&mut self, ctx, args...)` method generated for every RPC (through a new `ArgValue` trait). C++ SDK: `ackee::NetMode`, `ackee::net_server`, the `net_*` members, the three virtual callbacks, `ACKEE_RPC` (`ACKEE_FUNCTION` that fails to compile without an RPC kind) and `rpc(&Self::fire, args...)`, which finds the function's registered name by its member pointer (the C++ SDK's members read the context implicitly, so there is no `ctx` argument).
  - **Tests:** `check_net` in the script host's tests, run for `probe_rust.Netter` and `CppNetter` in C++20 and C++23: role and ownership answers standalone, as a client that owns and does not own the entity, and as a dedicated server; refused ownership changes and spawns on a client; a spawn's prefab request, position and owner marker; the RPC wrapper running the function in place without a session; `net_call_rpc` refused for a plain function; both connection callbacks; the notify function then `on_rep_notify` with the property name, and nothing for a property without `notify`. `sdk/cpp/tests/sdk_behavior.cpp` covers every C++ wrapper, `ACKEE_RPC`'s flags, `rpc()` by member pointer (sent, run here, and refused) and the three callbacks against the fake engine. `crates/ackee_engine/tests/net_abi.rs` runs `Netter` over the loopback: the server hears the client join, hands it the player (answers change on both sides, a client's attempt is refused), the client's wrapper sends a server RPC that runs only on the server while the server's runs in place, a property changed on the server notifies the client once and not the server, a spawned pawn reaches the client owned by it, and the server hears the client leave.
- [x] **Networked ragdolls:** the cosmetic and replicated modes described in Phase 8.
  - **Shipped:** `RagdollNetwork::{Cosmetic, Replicated}` on the `Ragdoll` component and a scene ragdoll's `network` setting (Cosmetic by default; an "On clients" choice in the inspector). The ragdoll records `RagdollCommand`s (mode changes, impulses, get-ups; at most 32 kept) that `take_commands` hands out and `apply_command` repeats, and `capture_network_pose` keeps a `NetworkPose` (the root bone's position and every bone's world rotation) while not kinematic. A server captures poses `NETWORK_POSE_RATE` (10) times a second; the `Ragdoll` replication source gained `pose` (the rotations as smallest-three quaternions, for replicated ragdolls only) and `root` fields, so they are sent at that rate. A cosmetic ragdoll's commands go out as `RAGDOLL` messages on the reliable ordered channel to the clients it is relevant to, which apply them to their copy, and the root position becomes a root target that pulls a simulated root bone toward the server's (a velocity change toward it, a share of the way each step, above a 5 cm dead zone). A replicated ragdoll's pose makes its client copy a puppet (`set_network_pose`): every body kinematic, following the pose blended from the previous one over a capture interval, each child bone placed at its rest offset from its parent, and the visible pose read back from the bodies; an empty pose (the server's ragdoll kinematic again) hands it back to its mode. Clients discard their own ragdolls' commands.
  - **Tests:** a unit test for recording, bounding and replaying commands and the puppet state without bodies; a round trip of every command message, with truncated and non-finite ones refused; the replication source's new fields. `crates/ackee_engine/tests/net_ragdoll.rs` builds the same generated humanoid on a dedicated server and a client (no GPU needed) twice, one cosmetic and one replicated, and knocks both over on the server with a mode change and a shove at the head: the cosmetic copy falls on the client from the server's commands and lands within 0.6 m of the server's; the replicated copy is a puppet whose every bone is within 15 cm and 0.3 rad of the server's; a get-up reaches the cosmetic copy (kinematic, no root target), and the puppet lets go once the server's doll has stood up.
- [x] **Dedicated server:** `runtime/ackee_server`, a headless real-time loop built on the `App::run_simulation` internals with no renderer or audio. `ackee run --server`, and `ackee package --server`, which writes a server `game.toml` (no window, listen address) next to the pack.
  - **Shipped:** `ackee_server` loads the modules and scene (or a pack), steps a `Simulation` (`App::into_simulation`) at the `[net]` tick rate in real time (sleeping to the next tick, skipping ahead when over 250 ms behind), serves it with `netplay::host_udp` as a dedicated server, prints joins, leaves and a status line once a minute (`--quiet`), runs until stopped or for `--frames`, then disconnects its clients and writes `--report`. Without a module or scene it reads `server.toml` beside itself (`--config` names another). `host_udp` / `join_udp` open insecure UDP sessions (`transport::udp::PROTOCOL_ID`, "ACKEE" plus the protocol version; a random 31-bit client id; the handshake still admits only the same game). The player gained `--listen addr:port` (a listen server) and `--connect host:port`, started once the level has loaded, and reads `[net]` from `game.toml`. `ackee run --server` runs the project's scene in the server on the project's port (or `--listen`); `ackee run --listen` / `--connect` pass through to the player, which also gets `--project` when `[net]` differs from the defaults. `ackee package --server` copies the server as `<name>_server` and writes `server.toml`: the package's `game.toml` (which now carries `[net]` when it isn't the defaults) with a `[server] listen = "0.0.0.0:<port>"` section; it refuses `--static`, since the server loads the module library. `LauncherConfig` gained optional, validated `net` and `server` sections.
  - **Tests:** `runtime/ackee_server/tests/server.rs` starts the server process on `127.0.0.1:0`, joins it from the test with `join_udp` in real time, watches the server's falling crate land on the client's floor, reads the server's "client N joined" and "client N left" lines for the client's id, and checks it stops cleanly and writes its report; bad `--listen` and `--config` values are reported. The CLI's packaging test packages `blaster_rust --server` and runs the packaged server from `server.toml` alone (loading the module, listening, stopping after 30 frames), and checks `--static --server` is refused. The launcher config test covers the new sections, their validation, and leaving default ones out.
- [ ] **Editor play-in-editor**
  - "Listen server + N clients" and "Dedicated server + N clients", running several worlds in one process over the loopback transport with network-condition simulation.
  - A dockable viewport per client with its own input focus, a network settings panel, and a stats overlay (RTT, loss, kbit/s, snapshot size, mispredictions).
  - Script host type records are shared across worlds, with instances kept per world.
- [ ] **Security:** size limits on every message, fuzzing of the snapshot and RPC decoders (`crates/ackee_net/fuzz`), and rejection of `RPC_SERVER` calls on entities the caller doesn't own.
- [ ] **Sample:** `samples/net_arena_rust`, `samples/net_arena_cpp`, `samples/net_arena_assets`. Up to 16 players with predicted movement, lag-compensated hitscan, pickups using RepNotify, a replicated score, interpolated physics crates, and ragdoll deaths sent by multicast.

**Done when:**
- [ ] `crates/ackee_net/tests/loopback.rs`: a server and two clients with recorded inputs and zero latency; client state equals server state every tick.
- [ ] With 150 ms latency, 20 ms jitter and 5% loss, the final server state equals the lossless run, mispredictions stay under a set limit, and interpolated entities never jump more than the teleport threshold.
- [ ] A C++ server with Rust clients, and a Rust server with C++ clients, produce the same reports as all-Rust and all-C++ runs (net_arena parity test in CI).
- [ ] net_arena uses 64 kbit/s or less per client with 16 bots (measured and asserted in the test).
- [ ] Play-in-editor with one server and two clients runs headless in `crates/ackee_editor_core/tests/net_pie.rs`.
- [ ] The fuzz targets run for 10 minutes in nightly CI without crashing.

**Risks:** script input changes from one global keyboard to per-connection input; the cost of rolling back whole-world physics; renet2 maintenance (keep the `Transport` trait narrow); several worlds sharing one script host; floating-point differences between C++ and Rust breaking reconciliation (the existing math-parity rules apply).

## Phase 10: Visual scripting. Milestone: "Graphs"
Blueprint-style graphs become a third gameplay language next to C++ and Rust. They sit behind the same component model, so reflection, saves, the inspector, hot reload and replication all work on them unchanged.

- [x] **Graph assets** (`crates/ackee_graph`: no UI, no `unsafe`, builds for wasm)
  - `*.graph.ron`: `GraphAsset { version, kind (Component, FunctionLibrary or MacroLibrary), variables, event_graphs, functions, macros }`.
  - Variables use reflection v2 types and flags (replicated, editable, saved).
  - Each node has a stable `id`, a string `key` (for example `flow.Branch`, `engine.Transform.SetLocalLocation`, `Pickup.Collect`), a position and default pin values. Files are written sorted by id so diffs stay small, and unknown keys become warnings instead of lost data.
  - **Shipped** (ADR 0023): `ackee_graph::asset`: `GraphAsset` with `Variable` (a `TypeExpr`, a `PropertyLiteral` default, `VariableFlag`s `replicated` / `save_game` / `transient` / `read_only` / `hidden`, `notify`, `range`, `step`, `quantization`, `tooltip`, `category`; `field` gives the reflection v2 `FieldDesc` and `default_value` the `PropertyValue`), `EventGraph`, `Function` (value `Param`s in and out, `FunctionFlag`s `pure` and the RPC kinds with `reliable`, `Local`s) and `Macro` (`exec` and `wildcard` pins allowed), each a `GraphBody` of `Node`s (`NodeId`, key, `pos`, `pins` and `settings` by name, `comment`), `Link`s between named pins (`PinRef`) and `Comment` boxes, with `next_id`, `links_from` / `links_to` and `remove_node`. `ackee_graph::types::TypeExpr` writes types as text (`f32`, `array<string>`, `Stats[3]`, `pickups.Mode`) and resolves enums and structs by name. `load` / `parse` read the version first (another version is refused, unknown fields are errors) and normalize; `to_ron` / `save` write the canonical layout: nodes and comments by id, links by their ends, flags sorted, one variable, parameter, node, link or comment per line, `\n` line ends. `validate` reports structural `Diagnostic`s (section, node, pin): kinds, names, duplicate ids, dangling links, contradictory variable and RPC flags, notify functions, defaults that don't fit; `unknown_keys` warns about nodes a registry doesn't know while keeping them.
  - **Tests:** unit tests for type expressions (parsing, printing, resolving), diagnostics, bodies, variable fields and every validation rule. `crates/ackee_graph/tests/assets.rs`: a hand-written, out-of-order door component loads sorted and valid; its canonical text matches `tests/data/door.graph.ron`, round-trips, equals what serde alone writes, and moving a node changes one line; a node with an unknown key keeps its pins and settings through a save; variables resolve to fields with metadata and defaults (an enum from a stand-in module, and an error without it); other versions, unknown fields, bad types, broken syntax and missing files are refused; a graph built in code validates and round-trips.
- [ ] **Node registry** (`crates/ackee_graph/src/registry.rs`)
  - Flow: Branch, Sequence, ForLoop, ForEach, While (with an iteration cap), Gate, DoOnce, FlipFlop, Select, Switch on int, enum or string.
  - Generated math and logic nodes for every v2 type.
  - Latent nodes: Delay, NextTick, Tween.
  - Host natives, get/set for any reflected component field, functions and events exposed by C++ and Rust modules (ABI 1.4 registry), and other graphs' functions and variables.
  - Events: BeginPlay, Tick, FixedTick, EndPlay, CollisionBegin/End, TriggerEnter/Exit, input action pressed/released, custom events (including RPC-flagged ones), RepNotify.
  - Networking nodes: a HasAuthority switch and IsLocallyControlled.
  - **Shipped** (everything but networking; ADR 0023): `ackee_graph::registry` (a module directory). `NodeRegistry::with_builtins()` resolves a `Node` (key and settings, in a `GraphContext`) to a `NodeDef`: pins (`PinDef` with a direction, `PinKind::Exec`, a `Value` type or a `Wildcard` group that may be an array or accept only enums or blendable types, and defaults), a `NodeKind` (`Pure`, `Impure`, `Entry`, `Latent`) and the `NodeOp` the compiler will lower. Keys: `flow.*` (Branch; Sequence with `outputs`; ForLoop; ForEach; While with `max_iterations`, 100,000 by default; Gate; DoOnce; FlipFlop; Select with `options`; SwitchInt / SwitchString with `cases` and SwitchEnum.<Enum>, a pin per case plus Default; Reroute), `math.<Op>.<type>` / `logic.*` / `string.*` / `entity.IsValid` / `convert.<from>.<to>` generated for integers, floats, vectors, colors, quaternions, matrices, booleans, strings, entities, assets and enums (`MathOp { func, ty }`), `latent.Delay` / `NextTick` / `Tween`, `event.BeginPlay` / `Tick` / `FixedTick` / `EndPlay`, the physics events (`CollisionBegin/End`, `TriggerEnter/Exit`, `ContactForce`, `JointBroken`, bound to the engine's `physics` event source), `event.InputPressed` / `InputReleased` with an `action`, `event.Custom` with a `name` and typed `params`; `function.Entry` / `Return` and `macro.Entry` / `Exit` with the enclosing function's or macro's pins; `self.get/set.<var>`, `self.call.<function or custom event>`, `self.macro.<name>`, `local.get/set.<name>`; and from added descriptions `native.<name>` (`add_natives`, graph-callable only), `get/set.<Type>.<field>` (`add_engine_components`, `add_component`; read-only fields have no setter), `call.<Type>.<function>` (graph-callable functions with a `Target` entity pin), `on.<Type>.<event>`, and graph assets through `add_graph` (components, `call.<Library>.<function>`, `macro.<Library>.<name>`). Types and components resolve by qualified name or by an unambiguous short name. `NodeDef::signature` gives a one-line form for snapshots, and `catalog(ctx)` lists every placeable node with its starting settings. `GraphAsset::check_nodes(&registry)` reports unknown nodes as warnings and, as errors, invalid settings, pin values of the wrong type (unknown pins warn), links from inputs, to outputs, to missing pins or between execution and value pins, a second link into a value input or out of an execution output, events outside event graphs, latent nodes in functions, state changes and impure calls in pure functions, variables and events outside components, a lifecycle event or custom event handled twice, several entry nodes, and custom events named like functions.
  - **Remaining:** HasAuthority, IsLocallyControlled, RPC-flagged custom events and RepNotify events, once Phase 9's ABI 1.6 is in.
  - **Tests:** `crates/ackee_graph/tests/registry.rs`: signatures of built-in math, logic, string, conversion, flow, event and latent nodes; parametric nodes following (and refusing) their settings, enums by short name until two modules share it; natives (graph-callable only), engine component fields (read-only ones without setters), a module component's functions and events; a graph's own variables, functions, custom events, locals, macros and function and macro ends in and out of place; graph assets registered as a component, a function library with several outputs and a macro library; a catalog whose every entry resolves; every built-in node well formed (unique pins, no output defaults, execution pins matching the kind); and `check_nodes` on a sound graph, the door, a graph with every kind of mistake, and a pure library function.
- [x] **Compiler** (`crates/ackee_graph/src/compile/`): graph → typed intermediate representation → register bytecode. Implicit conversion table, wildcard pin resolution, pure nodes evaluated once per execution step, and errors that point at node and pin ids.
  - **Shipped** (ADR 0024): `ackee_graph::compile` (also `GraphAsset::compile`) returns a `CompileOutput` with an optional `CompiledGraph` and every diagnostic. Stages: `validate` and `check_nodes`; flattening (nodes resolved, macro instances replaced by fresh copies of their bodies with links joined through the entry and exit tunnels and unconnected macro inputs' values passed on, 16 levels deep, self-expansion an error); typing (wildcards inferred from what feeds them, then from what they feed; `implicit_conversion` for integer widening, integers and `f32` to wider floats, `asset` to `string`, enums to `i32`; everything else an error at the input pin; undecided wildcards on linked nodes are errors; unconnected inputs become constants from the pin value, the pin default or the type's zero); pure-node cycles are errors; code generation. `compile::bytecode`: `CompiledGraph { variables (with defaults), bodies, functions, events, constants, names }`; a `Body` per event graph (an ubergraph: registers persist in the instance, one `EventEntry` per event with its parameter registers) and per function (`params`, `outputs`, `pure`; locals start at their defaults); `Instr` over `Reg` / `Operand` (register or constant): `Copy`, `Math { func, kind }`, `Convert`, `Select`, `ArrayLen` / `ArrayGet`, `LoadVar` / `StoreVar`, `Jump` / `JumpIf` / `JumpIfNot`, `Switch`, `CallLocal` / `Ret`, `LoopGuard`, `Call` / `CallEvent` / `CallNative` / `CallComponent` / `CallLibrary`, `GetField` / `SetField`, `Return`, `WaitSeconds` / `WaitTick` / `WaitElapsed`; an `Origin` (node, and id inside a macro) per instruction; `disassemble` prints a body. Every value output pin has a register; before an impure node runs, the pure nodes it depends on are evaluated once each; each execution input is compiled once and jumped to. Branch and switches jump; Sequence outputs and loop bodies are local calls; ForLoop, ForEach, While (with `LoopGuard`), Gate, DoOnce (state initialized on first run), FlipFlop, Delay, NextTick and Tween (a per-tick blend with `Lerp`, or `Slerp` for rotations) are lowered to instructions. Impure nodes nothing reaches are warnings, or errors when a running node reads their output; functions without an entry node are warnings; values from unknown nodes are errors.
  - **Tests:** `crates/ackee_graph/tests/compile.rs` (disassembly snapshots): a native call with a constant; pure nodes evaluated once per impure node with an implicit conversion; wildcards on ForEach, Select and enum equality inferred from their inputs and outputs; a pure function with parameters, a local and two outputs called from an event; Sequence, DoOnce, FlipFlop and SwitchInt; ForLoop, While, Delay and Gate across two events; a Tween blending a color; a macro expanded twice with its input value and origins, a macro reaching itself, and a waiting macro refused in a function; custom events, component calls and fields; type mismatches, an array wildcard fed a bool, an undecided Select; a pure cycle; a producer that never runs, a stray node, a function without entry, a value from an unknown node; the conversion table; and the door's instructions all pointing at its nodes. `tests/robustness.rs`: seeded random graphs from the registry's catalog (some with sensible links, some with nonsense) round-trip through RON and compile without panicking, and random edits of a graph file load or fail cleanly (`ACKEE_GRAPH_FUZZ_ITERATIONS`; 20,000 graphs ran clean, 1,244 of them compiling).
- [ ] **VM** (`crates/ackee_graph/src/vm/`)
  - A register interpreter over a `Value` enum.
  - Each instance's variables are laid out by host reflection.
  - Latent actions become suspended frames with resume conditions.
  - A budget of 1,000,000 instructions per event, after which it raises a runtime error.
  - Floating-point operation order matches glam and the C++ SDK math.
  - No JIT.
- [ ] **Third module language**
  - `ACKEE_LANGUAGE_GRAPH` and `ModuleSource::{Dynamic, Static, Graph}` in `ackee_script_host`.
  - Graph components use `ScriptSlot` with host-provided lifecycle callbacks.
  - A changed graph recompiles and reloads through the existing hot-reload path, restoring properties by name.
  - C++ and Rust code call graph functions through `call_function`.
- [ ] **Debugger** (`crates/ackee_editor_core/src/graph_debug.rs`)
  - Breakpoints are stored in the editor's user file, not the asset. Hitting one pauses the play-in-editor world.
  - Step over, into and out; call stack; last value on each pin; highlighting of the execution path over recent frames; filtering by instance.
- [ ] **Graph editor** (`crates/ackee_editor/src/graph/`, a custom egui widget unless `egui-snarl` supports egui 0.36 and the debug overlays)
  - Pan and zoom, fuzzy node search filtered by pin type, dragging a wire from a pin to create a node.
  - Reroute nodes, comment boxes, collapsing a selection into a function, copy and paste as RON.
  - A variables and functions panel, compile with an error list, find references.
  - Undo through `Edit::Graph` in `History`.
- [ ] **Stretch:** `ackee graph export --lang rust|cpp` generates SDK source code from a graph.
- [ ] **Samples**
  - `samples/demo_graph`: the Phase 3 demo components (`PlayerController`, `CameraFollow`, `Pickup`, `ScoreManager`) as graphs, using `samples/demo_assets`.
  - `samples/graph_interop_rust`, `samples/graph_interop_cpp`, `samples/graph_interop_assets`: a native `Keypad` component exposes `CheckCode` and `CodeAccepted`, and door graphs call and handle them.

**Done when:**
- [ ] demo_graph, demo_rust and demo_cpp produce identical reports and byte-identical screenshots (three-way parity).
- [ ] graph_interop passes parity with the Rust and the C++ host module running the same graphs.
- [ ] `crates/ackee_script_host/tests/graph_modules.rs`: graph hot reload keeps changed variables and applies new defaults.
- [ ] Functions exposed from C++ and from Rust produce identical node signatures (registry snapshot test).
- [ ] A headless debugger test hits a breakpoint, steps, reads a value and resumes.
- [ ] Compiler tests cover type mismatches, missing execution links and pure-node cycles, and the loader and compiler survive a 10-minute fuzz run. (The compiler tests are in; the loader and compiler run seeded random inputs in the test suite, and a cargo-fuzz target for the 10-minute run is still to come.)
- [ ] `crates/ackee_graph/benches/dispatch.rs`: event dispatch costs no more than 10× the equivalent native Rust component.

**Risks:** scope creep (ship a limited first node set); node-editor widget effort; pausing the single-threaded editor at a breakpoint; float parity in the VM; merge conflicts in graph files.

## Phase 11: macOS and Web. Milestone: "Everywhere"
The Web target has two tiers: **WebGPU** runs the Full feature set, and **WebGL2** runs Downlevel (CPU-binned clustered lights, baked GI, no compute).

- [ ] **macOS runtime**
  - Shadow-copied `.dylib`s are re-signed ad hoc (`codesign -s - -f`) so hot reload works on Apple Silicon.
  - Retina scale factor, Cmd shortcuts in the editor, a native app menu.
- [ ] **macOS packaging:** `ackee package --target macos`
  - The Phase 5 package layout (player, module, `<project>.ackpak`, `game.toml`) wrapped in a `.app` bundle: Info.plist, `.icns`, pack and `game.toml` under `Contents/Resources`. Optional universal2 build via `lipo`.
  - Saves go to `~/Library/Application Support/<game>`, next to the existing `%APPDATA%` and `$XDG_DATA_HOME` locations.
  - Shipped builds link modules statically (Phase 6), so the hardened runtime needs no library-validation exceptions.
  - `--sign <identity> --entitlements <file>`; notarization with `notarytool` is documented, with the user supplying credentials.
- [ ] **macOS CI:** editor screenshot test, C++ SDK builds with Apple Clang (C++20/23, modules off) and Homebrew LLVM 18 (modules on), and a `.app` smoke run.
- [ ] **Web player** (`runtime/ackee_player/src/web.rs`)
  - `wasm32-unknown-unknown` with wasm-bindgen, started through winit's `spawn_app`.
  - Canvas sizing and DPI, pointer lock, fullscreen, pausing when the tab is hidden.
  - Single-threaded (no SharedArrayBuffer). wgpu objects live in `NonSend` resources.
  - Tier detection: a WebGPU adapter means Full, otherwise WebGL2 means Downlevel. `?tier=webgl2` forces Downlevel.
- [ ] **Web assets and saves**
  - An `Http` source for `ackee_vfs` streams the `.ackpak` with progress reporting and mounts it like a local pack, so gameplay paths are unchanged.
  - Cooked textures (Phase 7) use BC7 when the browser supports `texture-compression-bc`, and RGBA8 mips otherwise.
  - A `SaveStore` trait: the per-user save directory on native, IndexedDB on the web.
  - `game.toml` is read from the page's URL.
- [ ] **Web audio:** an `ackee_audio` backend that runs kira on the main thread with cpal's WebAudio host, unlocked on the first user gesture.
- [ ] **Web scripting:** static linking only.
  - Rust game code links into the generated web player crate.
  - C++ game code is compiled with wasi-sdk clang (C++20+, libc++) into wasm32 object files and linked into the same wasm binary, with a small shim for the libc/WASI imports it needs (console output, clock, allocator).
  - C++ exceptions use `-fwasm-exceptions` where the toolchain supports it; otherwise the SDK's exception containment logs and aborts.
  - Graph modules run unchanged.
- [ ] **Web networking:** an `ackee_net` WebTransport client with a WebSocket fallback. `ackee_server` accepts UDP, WebTransport and WebSocket connections at once.
- [ ] **CLI:** `ackee package --target web` produces index.html, the JS glue, the wasm (optimised with `wasm-opt`) and the pak. `ackee serve` serves it with correct MIME types and rebuilds on change. The editor is not planned for the web.
- [ ] **Web CI**
  - Pinned wasm-bindgen-cli and wasi-sdk versions.
  - `wasm-bindgen-test --headless --chrome` for ecs, reflect, the graph VM and the physics determinism hash.
  - Playwright tests in `tests/web/` load builds with `?replay=<file>&frames=360&report=1` in headless Chrome on both tiers and collect the report JSON and a canvas PNG.

**Done when:**
- [ ] The macOS job is green: Rust tests, Metal rendering, spinner and demo parity (C++ vs Rust), editor screenshots, and the `.app` smoke run.
- [ ] Web builds of spinner, demo and demo_graph (both Rust and C++) pass Playwright parity on the WebGPU and WebGL2 tiers, and in deterministic mode the web demo report equals the native one.
- [ ] The lights sample renders on both web tiers within their light budgets.
- [ ] A browser net_arena client (Rust and C++ builds) plays a scripted match against a native `ackee_server` in CI.
- [ ] The demo wasm is at most 15 MB raw and 5 MB brotli-compressed (checked in CI).

**Risks:** the C++-to-wasm toolchain (libc++, exceptions); WebGPU availability and flakiness in headless CI (fallback: a self-hosted GPU runner); float render targets on WebGL2; Safari's WebGPU and WebTransport gaps (WebSocket fallback); single-threaded physics performance in the browser.

## Phase 12: Terrain. Milestone: "Open World"
- [ ] **Terrain data** (`crates/ackee_terrain`)
  - A `Terrain { asset, world_size, height_scale }` component.
  - A `*.terrain.ron` manifest plus per-tile binaries: 257×257 16-bit heights, two RGBA8 splat maps (up to 8 layers), a hole mask and a foliage density map.
  - Tiles are cooked into the pak with content hashes.
- [ ] **Rendering:** a CDLOD quadtree with geomorphing (continuous level of detail with smooth transitions)
  - One shared 32×32 grid mesh, instanced per quadtree node (offset, scale, LOD level, morph range).
  - The vertex shader reads heights with `textureLoad` and filters them manually, which also works on WebGL2.
  - Skirts along tile edges hide gaps between streamed LODs.
  - Terrain renders into the cascaded shadow maps at a coarser LOD.
- [ ] **Terrain materials:** splat blending with height-based transitions using albedo, normal and ORM texture arrays, triplanar mapping on steep slopes, and macro variation. Downlevel uses 4 layers, with triplanar only at the nearest LOD.
- [ ] **Physics:** a rapier `HeightField` for each tile around every `StreamingSource` (cameras and players; on the server, every connected player). Holes remove heightfield cells.
- [ ] **Streaming:** `TerrainStreamer` loads tiles in priority rings through the async VFS, uploads at most 2 tiles to the GPU per frame, and evicts least-recently-used tiles. Servers run physics-only streaming.
- [ ] **Foliage**
  - `FoliageLayer` assets: mesh LODs, density, scale and rotation ranges, slope and height rules, cull distance, wind.
  - Grass is generated deterministically per cell from a hash seed and the density map, so it isn't stored.
  - Painted trees are stored per tile with capsule colliders.
  - Compute culling with indirect draws on Full, CPU culling on Downlevel.
- [ ] **ABI 1.8:** `terrain_height_at`, `terrain_normal_at` and `terrain_layer_at` (for example, to choose footstep sounds).
- [ ] **Editor tools** (`crates/ackee_editor/src/terrain/`, operations in `crates/ackee_editor_core/src/terrain.rs`)
  - Create terrains; import and export 16-bit PNG or RAW heightmaps.
  - Sculpt brushes (raise/lower, smooth, flatten, noise, ramp), layer painting, holes, foliage painting and erasing. Brush falloff and strength with a preview decal.
  - Edits happen on the CPU and re-upload only the dirty region.
  - Undo through `Edit::TerrainPatch { tile, rect, before, after }` (zstd-compressed), merged per brush stroke. Only changed tiles are saved.
- [ ] **Networking:** the terrain asset hash is part of the connect check.
- [ ] **Sample:** `samples/terrain_rust`, `samples/terrain_cpp`, `samples/terrain_assets`. A 2×2 km island (8×8 tiles) with a character walking on the heightfield, rolling physics balls, footstep sounds chosen by layer, grass and trees.

**Done when:**
- [ ] The terrain sample passes parity (report and screenshots) in CI, and Playwright parity on the WebGPU and WebGL2 tiers.
- [ ] Crack test: a flat terrain over a red clear colour, rendered from 50 camera positions across LOD and tile boundaries, shows no red below the horizon.
- [ ] `terrain_height_at` agrees with a physics raycast within 1 cm at 10,000 random points.
- [ ] A 4 km fly-through stays within the tile memory budget and the character never lacks a collider underneath.
- [ ] Sculpt, paint and undo pass `ackee_editor_core` tests, and saving then reloading gives byte-identical files.
- [ ] The sample renders in 16.6 ms or less per frame at 1080p with foliage on the RTX 4070 (recorded in `docs/perf.md`).

**Risks:** height precision and texture-format limits on WebGL2; hitches while streaming; foliage draw counts on Downlevel; the amount of editor tool work.

## Phase 13: Dynamic global illumination. Milestone: "Global Illumination"
Builds on Phase 7's baked GI. On the Full tier, lighting updates live as lights, doors and time of day change.

- [ ] **DDGI probe volumes** (dynamic diffuse global illumination)
  - Cascades around the camera.
  - Each probe stores octahedral irradiance (8×8) and distance moments (16×16) in atlases, with Chebyshev visibility tests to reduce light leaking.
  - Probes are classified and relocated out of geometry. An eighth of the probes update each frame with 64–144 rays each, with the ray rotation seeded by frame index so results are deterministic.
- [ ] **Scene representation for rays:** a voxel clipmap (3 cascades × 64³ holding albedo, emissive and normal) voxelized in compute. Direct light from the clustered lights is injected into it, and terrain is added as a heightfield. Rays are marched through it in compute.
- [ ] **Optional hardware ray tracing:** DDGI rays use wgpu ray queries on adapters that support them (Vulkan, DX12, Metal).
- [ ] **Integration:** shading falls back from DDGI to the baked probe volume to IBL and spherical harmonics. WebGPU uses reduced settings, and WebGL2 stays on baked GI.
- [ ] **Reflections:** screen-space reflections on Full, falling back to reflection probes, with specular occlusion from GTAO.
- [ ] **Editor:** probe and voxel debug views, GI settings, and "Bake from DDGI" to produce a baked volume for the Downlevel tier and the web.
- [ ] **Sample:** `samples/gi_rust`, `samples/gi_cpp`, `samples/gi_assets`. A Cornell-box-style room with a day/night cycle and a gameplay-controlled door that changes the indirect light.

**Done when:**
- [ ] The gi sample passes parity (report and screenshots on the same GPU) in CI.
- [ ] Convergence test: after N frames, indirect brightness in the test regions is within 10% of the `ackee_bake` CPU path-traced reference, and the light-leak test room stays under its threshold.
- [ ] GI costs at most 3 ms at 1080p on the RTX 4070 and 6 ms on Apple M-series (recorded in `docs/perf.md`), and the reduced settings render in the WebGPU Playwright job.

**Risks:** compute performance on the web and on Metal; voxel light leaking and temporal stability; tuning effort.

## Planned design records
Each is written as an ADR in `docs/adr/` when its phase starts. Phase 5 used 0006 (content packs) and 0007 (immediate-mode UI), so these continue from 0008, numbered in the order they are written.

| Phase | Decision record | Summary |
|---|---|---|
| 6 | Transform hierarchy (ADR 0009) | Local `Transform` plus computed `GlobalTransform`; V1.1 transform ABI keeps world-space meaning; nested scene children. |
| 6 | Static-link module mode | Completes what ADR 0006 deferred: modules registered with `ScriptHost::register_static`, a generated player per game, no hot reload; required on the web. |
| 6 | Asynchronous VFS sources | A `Source` trait behind `ackee_vfs` mounts (pack, directory, HTTP), `read_async`, and no `std::fs` fallback on wasm. |
| 6 | Reflection v2 and ABI extension tables (ADR 0011, ADR 0012) | Freeze V1 descriptor structs; trailing `ext` pointer gated by `abi_minor >= 3`; host-allocated strings and arrays. |
| 6 | Function and event registry (ADR 0012) | `AckeeFunctionInfo` / `AckeeEventInfo` with `AckeeValue` arguments; one registry for natives, graphs, RPCs and `call_function`. |
| 6 | Reflected engine components and stable identities (ADR 0013) | `Reflect` derive for engine types and an `EngineComponents` registry; typed scene sections stay. `SceneId` at authoring (runtime ids above 2^40), `NetId` at runtime (derived from `SceneId` for level entities); binary value encoding with a schema hash. |
| 6 | Schedule, fixed update and interpolation (ADR 0008) | Named stages, `FixedUpdate`, `on_fixed_tick`, interpolation by `alpha()`; still single-threaded. |
| 6 | ECS additions (ADR 0010) | Filters, change ticks, command buffers, `NonSend` resources (instead of wgpu's `fragile-send-sync-non-atomic-wasm`). |
| 6 | Render graph and capability tiers (ADR 0015) | Passes declare textures and run in validated insertion order with culling and a transient pool; Full (WebGPU baseline) and Downlevel (WebGL2); every feature states its behaviour per tier; preprocessed, hot-reloadable WGSL. Supersedes the render-graph wording in ADR 0003. |
| 6 | Physics determinism and snapshots (ADR 0014) | Opt-in `enhanced-determinism` as a player build feature required by `[physics] deterministic`; full snapshot/restore for rewind; FNV world hash compared against a reference. |
| 7 | Clustered forward shading (ADR 0017) | 16×9×24 exponential froxels; compute culling on Full, CPU binning on Downlevel, tested to match exactly. |
| 7 | Baked GI and IBL (ADR 0018) | Cooked IBL plus L1 SH probe volumes from a deterministic CPU path tracer, which also serves as the reference for DDGI. |
| 8 | Joints as components | `Joint` on body B referencing A; impulse joints by default, multibody opt-in; per-axis limits; PD motors. |
| 8 | Collision layers | 32 named layers and a filter matrix in `ackee.toml`, mapped to rapier `InteractionGroups`. |
| 8 | Animation layers and pose overrides | `Animator` exposes local poses, masked layers and a per-joint override hook that ragdolls and future IK write into. |
| 8 | Ragdoll architecture | Internal bodies with bone ids in `user_data`; kinematic, dynamic, powered and partial modes; get-up blending; fixed-update ordering. |
| 9 | Networking model (ADR 0020) | Server-authoritative ticks, acked-baseline deltas, owner prediction with re-simulation, interpolation, lag compensation. |
| 9 | Transport (ADR 0019) | renet2 behind a narrow `Transport` trait (custom fallback); WebTransport and WebSocket for browsers; loopback plus condition simulator. |
| 9 | Replication schema (ADR 0021) and RPCs (ADR 0022) | Schema from reflection flags and quantization, hash checked on connect; RPC kinds, ownership checks, rate limits. |
| 10 | Visual scripting execution | Bytecode VM in the host as the third module language; no JIT; instruction budgets; native export later. |
| 10 | Graph asset format (ADR 0023) | RON with stable node ids and string keys; sorted output; unknown keys become warnings. |
| 10 | Graph editor widget | Custom egui widget (or `egui-snarl`); debugger state kept out of assets. |
| 11 | Web platform | wasm-bindgen, single-threaded, async init, IndexedDB saves, WebGPU→WebGL2 tier selection. |
| 11 | C++ modules on the web | wasi-sdk objects statically linked into the Rust wasm. Rejected: Emscripten (toolchain friction with wgpu) and side modules (separate memory breaks the pointer-based ABI). |
| 11 | macOS packaging and signing | `.app` bundles, ad-hoc signing for dev hot reload, Developer ID plus notarization for shipping. |
| 12 | Terrain | CDLOD with geomorphing, WebGL2-safe vertex texture fetch, 257² tiles, per-tile heightfields, ring streaming, procedural grass. |
| 13 | Dynamic GI | DDGI probes traced through a compute voxel clipmap; hardware RT optional; Downlevel uses baked GI. |
| all | Parity and golden-image policy | Byte-identical C++ vs Rust (and graphs) on the same machine; SSIM tolerance across platforms and tiers; performance budgets measured by hand. |

## Future and stretch
Multi-threaded system scheduler, hardware ray-traced reflections, mesh shaders and virtual geometry, mobile targets, exporting graphs to native code, and a restricted C++→Rust conversion tool for porting math and utility code.
