# Ackee Engine

A 3D game engine written in Rust, inspired by Unity and Unreal. Write gameplay code in **C++** or **Rust**, whichever you prefer.

> **Status:** Phase 1 (core runtime). A textured glTF cube renders and spins; scripting arrives in Phase 2. See [docs/ROADMAP.md](docs/ROADMAP.md).

## Goals
- **Two gameplay languages.** C++ developers write normal modern C++ against the Ackee C++ SDK and never need to touch Rust. Rust developers use the Rust SDK. Both languages talk to the engine through the same stable C ABI, and both hot-reload.
- **Familiar concepts.** Actors and components, lifecycle callbacks (`on_begin_play`, `on_tick`, `on_end_play`), reflected properties that show up in the editor, prefabs, and a visual editor.
- **Modern baselines only.** C++20 or newer and Rust edition 2024 or newer.
- **Platforms:** Windows and Linux first, using wgpu (DX12/Vulkan).

## A taste of the API (planned, Phase 2)

C++ (C++20 or newer):
```cpp
#include <ackee/ackee.hpp>

class Spinner : public ackee::Component {
    ACKEE_COMPONENT(Spinner)
public:
    ACKEE_PROPERTY(float, speed) = 90.0f;
    void on_tick(float dt) override { transform().rotate_y(speed * dt); }
};
ACKEE_REGISTER(Spinner);
```

Rust (edition 2024 or newer):
```rust
use ackee::prelude::*;

#[derive(Component, Reflect, Default)]
pub struct Spinner { #[property] speed: f32 }

impl Behaviour for Spinner {
    fn on_tick(&mut self, ctx: &mut Ctx, dt: f32) { ctx.transform().rotate_y(self.speed * dt); }
}
ackee::register!(Spinner);
```

## Repository layout
| Path | Contents |
|---|---|
| `crates/` | Engine crates (core, ECS, render, assets, physics, audio, scripting, editor, CLI) |
| `sdk/rust/` | Rust SDK and proc macros |
| `sdk/cpp/` | C++20+ SDK (headers, optional `import ackee;` module, CMake package) |
| `runtime/ackee_player/` | Standalone game player |
| `samples/` | Samples and demos, each in both Rust and C++ |
| `docs/` | Architecture, roadmap, and decision records |

## Building

Requirements:
- Rust 1.87 or newer (installed with [rustup](https://rustup.rs)). On Windows, use the MSVC toolchain.
- C++ SDK: CMake 3.28+, Ninja, and one of MSVC 19.38+ (VS 2022 17.8), Clang 17+, or GCC 13+. Modules need GCC 14+.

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

```bash
cmake -S sdk/cpp -B build/sdk -G Ninja -DCMAKE_CXX_STANDARD=20
cmake --build build/sdk
ctest --test-dir build/sdk --output-on-failure
```

## License
Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
