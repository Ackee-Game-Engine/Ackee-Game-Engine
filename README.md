<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/branding/ackee-engine-logo-dark.svg">
  <img src="docs/branding/ackee-engine-logo.svg" alt="Ackee Engine" width="400">
</picture>

A 3D and 2D game engine written in Rust, inspired by Unity and Unreal. Write gameplay code in **C++** or **Rust**, whichever you prefer.

> **Status:** Phase 12 (terrain) is in progress: tiled terrain data with content hashes and cooking, CDLOD rendering with textured splat layers on both render tiers, physics height fields, streaming, grass and trees, height/normal/layer queries for gameplay code (scripting API 1.8), the editor's sculpting, painting and heightmap tools, the terrain hash in the network connect check, and the island sample in both languages have landed. macOS and Web (Phase 11) are deferred while development focuses on Windows. Phase 9 (networking) is done: the transport layer (loopback with simulated network conditions, and UDP with connect tokens and encryption), server-authoritative replication with delta snapshots, networked input, client prediction, interpolation, RPCs, lag compensation, networked ragdolls, the networking ABI, a dedicated server and networked play in the editor for gameplay code in both languages, message limits, fuzzed decoders and disconnection of misbehaving clients, and the net arena sample with tests of a bad link, mixed-language servers and clients, and bandwidth have landed. Phase 10 (visual scripting) is done too: graph assets, a fuzzed compiler and a VM within 10× of native gameplay code, and graphs as a third gameplay language that projects load and package, including games written in graphs alone edited in the editor's graph editor with a debugger. Two sample games (a 3D demo and a 2D arcade game), a night market lighting showcase, a ragdoll playground, a networked arena, a graph interop sample and an island run with identical gameplay in C++ and Rust, edit in the Ackee Editor, and package into standalone game folders. See [docs/ROADMAP.md](docs/ROADMAP.md).

**Documentation:** [the Ackee book](docs/book/src/SUMMARY.md) (build it with `mdbook build docs/book`, or run the *Publish the book* workflow to put it on GitHub Pages).

## Goals
- **Two gameplay languages.** C++ developers write normal modern C++ against the Ackee C++ SDK and never need to touch Rust. Rust developers use the Rust SDK. Both languages talk to the engine through the same stable C ABI, and both hot-reload.
- **Familiar concepts.** Actors and components, lifecycle callbacks (`on_begin_play`, `on_tick`, `on_end_play`), reflected properties that show up in the editor, prefabs, and a visual editor.
- **Batteries included.** PBR rendering with texture maps and material files, clustered point and spot lights, cascaded and local shadows, image-based lighting and baked light probes, ambient occlusion, TAA and FXAA, HDR bloom, skinned glTF animation, sprites, particles, in-game UI, physics (rapier), audio (kira), input maps with record/replay, a frame profiler, and `ackee package` for shipping.
- **Modern baselines only.** C++20 or newer and Rust edition 2024 or newer.
- **Platforms:** Windows and Linux first, using wgpu (DX12/Vulkan).

## Play the samples

Each sample is the same game written twice, and CI checks that both versions play and render identically.

![Ackee Blaster running in the editor](docs/book/src/images/blaster.png)

**Ackee Blaster** (2D): [samples/blaster_cpp](samples/blaster_cpp/src) (C++20) and [samples/blaster_rust](samples/blaster_rust/src/lib.rs) (Rust), sharing [samples/blaster_assets](samples/blaster_assets/level.ron). Sprites, particles, UI text, prefabs and seeded randomness.

**The demo** (3D): [samples/demo_cpp](samples/demo_cpp/src) and [samples/demo_rust](samples/demo_rust/src/lib.rs), sharing [samples/demo_assets](samples/demo_assets/level.ron). A character controller, physics, pickups, save/load and an animated robot. [samples/demo_graph](samples/demo_graph/graphs) is the same game in visual scripts alone, and plays identically.

**The night market** (lights): [samples/lights_cpp](samples/lights_cpp/src) and [samples/lights_rust](samples/lights_rust/src/lib.rs), sharing [samples/lights_assets](samples/lights_assets/level.ron). 480 flickering lanterns and 20 shadowed stall lamps, a night sky lighting the scene, baked light probes, ambient occlusion and TAA.

**The ragdoll playground** (physics): [samples/ragdoll_playground_cpp](samples/ragdoll_playground_cpp/src) and [samples/ragdoll_playground_rust](samples/ragdoll_playground_rust/src/lib.rs), sharing [samples/ragdoll_playground_assets](samples/ragdoll_playground_assets/level.ron). Powered ragdolls that flinch, fall and get up, a rope bridge, a motorised elevator and a bullet gallery with continuous collision detection.

**The net arena** (networking): [samples/net_arena_cpp](samples/net_arena_cpp/src) and [samples/net_arena_rust](samples/net_arena_rust/src/lib.rs), sharing [samples/net_arena_assets](samples/net_arena_assets/level.ron). Up to 16 players over the network with predicted movement, lag-compensated hitscan, a replicated score, RepNotify pickups, interpolated crates and ragdoll deaths; a C++ server takes Rust clients.

**OrchestrateLang showcase** (scripting layer): [samples/orchestrate_showcase_rust](samples/orchestrate_showcase_rust/scripts/main.orch), with [samples/orchestrate_showcase_assets](samples/orchestrate_showcase_assets/level.ron). An [OrchestrateLang](docs/book/src/orchestratelang.md) director over a Rust beacon, with a quest log in Python; needs the `orchestrate` compiler.

**The island** (terrain): [samples/terrain_cpp](samples/terrain_cpp/src) and [samples/terrain_rust](samples/terrain_rust/src/lib.rs), sharing [samples/terrain_assets](samples/terrain_assets/level.ron). A 2 × 2 km streamed heightfield island with four splat layers, grass and palms, footsteps chosen by the ground underfoot and boulders rolling down the hill.

**The character studio** (characters): [samples/character_cpp](samples/character_cpp/src) and [samples/character_rust](samples/character_rust/src/lib.rs), sharing [samples/character_assets](samples/character_assets/level.ron). A procedural skinned figure — body, face, hair and clothes, with baked colour, normal, roughness and occlusion maps — turning under a three-point studio rig with image-based lighting, shadows, ambient occlusion and TAA.

**Graph interop** (visual scripting): [samples/graph_interop_cpp](samples/graph_interop_cpp/src) and [samples/graph_interop_rust](samples/graph_interop_rust/src/lib.rs), sharing the door graphs in [samples/graph_interop_assets](samples/graph_interop_assets/graphs). A native keypad that graphs call and listen to, and that calls the graph back.

![The night market sample](docs/book/src/images/night_market.png)

```bash
cargo build -p ackee_cli -p ackee_player
```
```bash
target/debug/ackee run samples/blaster_cpp
```
```bash
target/debug/ackee run samples/demo_rust
```
```bash
target/debug/ackee run samples/lights_rust
```

Blaster: **arrows/WASD** to fly, **Space** to fire, **R** to restart. Demo: **WASD** or arrows to move, **Space** to jump, **Q/E** to orbit the camera, **F5** quick save, **F9** quick load. **Esc** quits either one.

Watch a recorded run instead of playing:
```bash
target/debug/ackee run samples/demo_rust --replay samples/demo_assets/replays/collect.ron
```

## Open the editor

![The Ackee Editor with the demo level](docs/book/src/images/editor.png)

```bash
cargo build -p ackee_cli -p ackee_player -p ackee_editor
```
```bash
target/debug/ackee edit samples/demo_rust
```

`ackee edit` builds the project's gameplay module and opens its startup scene. Works the same for `samples/demo_cpp`.

- **Viewport:** right-drag to look (with WASD/QE to fly), middle-drag to pan, Alt+left-drag to orbit, wheel to zoom, **F** to frame the selection. Click to select; **W/E/R** switch between move, rotate and scale gizmos. Drag prefabs and models from the content browser into the view.
- **Inspector:** edits every component, including gameplay properties reflected from C++ or Rust.
- **Undo/redo:** Ctrl+Z / Ctrl+Y. **Save:** Ctrl+S.
- **Play:** Ctrl+P or the Play button runs the scene in the editor with the game camera and keyboard. Stop restores the scene as it was.
- **Build:** rebuilds the gameplay module; the editor hot-reloads it.
- **Profiler:** the Profiler tab records frame times and breaks each frame down by system, component type and render pass.

## Ship a game

```bash
target/debug/ackee package samples/blaster_rust
```

This builds the gameplay module in release mode, cooks the assets into one content pack (glTF models are pre-imported, material textures are block-compressed with mips, HDR skies are pre-filtered, and scenes, prefabs, input maps and baked light probes are validated), and assembles `samples/blaster_rust/dist/blaster_rust/`: the game's executable, its module, the `.ackpak` pack and `game.toml`. Zip the folder and share it; the executable starts the game with no arguments. For shipping builds, build the tools with `--release` first. See [Cooking and packaging](docs/book/src/packaging.md).

## Writing gameplay code

C++ (C++20 or newer), from [samples/spinner_cpp](samples/spinner_cpp/src/spinner.cpp):
```cpp
#include <ackee/ackee.hpp>

class Spinner : public ackee::Component {
    ACKEE_COMPONENT(Spinner)
public:
    ACKEE_PROPERTY(float, degrees_per_second) = 90.0f;

    void on_tick(float dt) override {
        transform().rotate_y(degrees_per_second * std::numbers::pi_v<float> / 180.0f * dt);
    }
};
ACKEE_REGISTER(Spinner);
```

Rust (edition 2024 or newer), from [samples/spinner_rust](samples/spinner_rust/src/lib.rs):
```rust
use ackee::prelude::*;

#[derive(Component, Debug)]
pub struct Spinner {
    #[property]
    degrees_per_second: f32,
}

impl Default for Spinner {
    fn default() -> Self { Self { degrees_per_second: 90.0 } }
}

impl Behaviour for Spinner {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.transform_mut().rotate_y(self.degrees_per_second.to_radians() * dt);
    }
}

ackee::module!("spinner_rust", [Spinner]);
```

Create, run and hot-reload a project:
```bash
cargo build -p ackee_cli -p ackee_player
```
```bash
target/debug/ackee new my_game --lang cpp
```
```bash
target/debug/ackee run my_game
```
Leave it running, edit `my_game/src/rotator.cpp`, then in a second terminal:
```bash
target/debug/ackee build my_game
```
The running game swaps in the new code. Properties you changed at runtime keep their values; properties still at their default pick up the new default.

## Repository layout
| Path | Contents |
|---|---|
| `crates/` | Engine crates (core, ECS, render, assets, physics, audio, scripting, editor, CLI) |
| `sdk/rust/` | Rust SDK and proc macros |
| `sdk/cpp/` | C++20+ SDK (headers, optional `import ackee;` module, CMake package) |
| `runtime/ackee_player/` | Standalone game player |
| `runtime/ackee_server/` | Dedicated server for networked games |
| `samples/` | Samples and demos, each in both Rust and C++ |
| `docs/` | The Ackee book (`docs/book`), architecture, roadmap, and decision records |

## Building

Requirements:
- Rust 1.96 or newer (installed with [rustup](https://rustup.rs)) for the engine, editor, player and SDK. On Windows, use the MSVC toolchain.
- C++ modules and the C++ SDK: CMake 3.28+ and one of MSVC 19.38+ (VS 2022 17.8), Clang 17+, or GCC 13+. `import ackee;` additionally needs Ninja (or VS 17.8+) and GCC 14+ on Linux.

```bash
cargo build --workspace
cargo test --workspace
```

Run the Phase 1 milestone (Esc closes the window):
```bash
cargo run -p ackee_player --example spinning_cube
```

Or render it without a window and save a screenshot:
```bash
cargo run -p ackee_player --example spinning_cube -- --frames 90 --screenshot cube.png
```

Test the C++ SDK on its own:
```bash
cmake -S sdk/cpp -B build/sdk -G Ninja -DCMAKE_CXX_STANDARD=20
cmake --build build/sdk
ctest --test-dir build/sdk --output-on-failure
```

Run the checks from the CI workflow locally (formatting, clippy on stable and 1.96, all tests with GPU and C++ tests required, C++/Rust replay parity for every sample in `samples/parity.toml`, the physics determinism hash, Miri, the book, the C++ SDK with MSVC and, through WSL, with GCC 13/14 and Clang 18, and a wasm32 check of the runtime crates); logs go to `target/ci-local/`. Pass step names to run only some of them:
```bash
scripts/ci-local.sh
```

## License
Proprietary. Copyright (c) 2026 Ackee Engine. All rights reserved. See [LICENSE](LICENSE).
