# Introduction

<img class="ackee-logo ackee-logo--light" src="images/ackee-engine-logo.svg" alt="Ackee Engine">
<img class="ackee-logo ackee-logo--dark" src="images/ackee-engine-logo-dark.svg" alt="Ackee Engine">

Ackee is a game engine written in Rust, inspired by Unity and Unreal. You write gameplay in
**C++20** (or newer) or **Rust** (edition 2024 or newer), whichever you prefer. Both languages
use the same engine features, both hot-reload, and a scene works with either.

```cpp
// C++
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

```rust
// Rust
#[derive(Component, Debug)]
pub struct Spinner {
    #[property]
    degrees_per_second: f32,
}

impl Behaviour for Spinner {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.transform_mut().rotate_y(self.degrees_per_second.to_radians() * dt);
    }
}
```

## What you get

- **Components with lifecycle callbacks** (`on_begin_play`, `on_tick`, `on_end_play`) and
  **reflected properties** that show up in the editor and in save games.
- **Scenes and prefabs** in readable RON files.
- **3D rendering:** physically based materials with texture maps and material files,
  directional, point and spot lights, cascaded shadows, sky lighting and baked light probes,
  ambient occlusion and anti-aliasing, HDR, bloom, tonemapping, and skinned glTF models with
  animation blending.
- **2D rendering:** sprites, sprite sheets and animations, and an orthographic camera.
- **Particles**, **in-game UI** (text, rectangles, images), **physics** (rapier), **audio**
  (kira), **input action maps**, and recording and replaying input.
- **An editor** with a viewport, gizmos, hierarchy, inspector, content browser, play-in-editor,
  undo/redo and a profiler.
- **Shipping:** `ackee package` builds a release module, cooks the assets into one content pack
  and assembles a game folder you can zip and hand out.

## How it fits together

Gameplay code is built into a *module* (a shared library). The engine loads it and talks to it
through a stable, versioned C ABI. The C++ SDK and the Rust SDK are thin, idiomatic layers over
that ABI. The engine and your module are built separately, with any supported compiler, and can
be swapped while the game runs.

```text
 Your game (C++ module  |  Rust module)
        │  C++ SDK                │  Rust SDK
        └──── stable C ABI (ackee_api.h) ────┘
 Engine (Rust): scenes · ECS · rendering · physics · audio · assets · input
 Platform: winit · wgpu (DirectX 12 / Vulkan)
```

Ackee runs on **Windows** and **Linux**.

## About this book

The first chapters get you from a fresh checkout to a running game. The middle chapters cover
each engine feature, always with both languages side by side. The reference chapters describe
the command-line tool, the file formats and the engine's architecture.

Every sample in the repository exists in both languages, and CI checks that the C++ and Rust
versions play and render identically.
