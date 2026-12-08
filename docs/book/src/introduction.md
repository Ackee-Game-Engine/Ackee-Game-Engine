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

- **Components with lifecycle callbacks** (`on_begin_play`, `on_fixed_tick`, `on_tick`,
  `on_end_play`) and **reflected properties, functions and events** that show up in the editor
  and in save games.
- **Scenes and prefabs** in readable RON files.
- **3D rendering:** physically based materials with texture maps, material files and the glTF
  material extensions, subsurface scattering, directional, point, spot and area lights with
  IES profiles, cascaded and local shadows that can be soft and in contact, sky lighting, baked
  light probes and dynamic global illumination, screen-space and hardware ray-traced
  reflections, a computed sky and atmosphere, volumetric fog, decals, mesh LODs, ambient
  occlusion and anti-aliasing, and skinned glTF models with animation blending.
- **[Upscaling and frame generation](upscaling.md):** drawing below the window's size and
  reconstructing it with AMD's FSR 3.1 (ported to Ackee's own shaders, so it is deterministic)
  on any GPU, FSR 1 on WebGL2-class ones, and NVIDIA DLSS, DLAA and Ray Reconstruction where
  NVIDIA's libraries are installed; and frame generation in the windowed player.
- **Cameras and post-processing:** a physical camera, exposure that can meter itself, depth of
  field, motion blur, bloom, a choice of tonemappers, colour grading and film effects, and
  render volumes that blend all of it by where the camera stands.
- **Geometry at scale:** the GPU culls and draws a scene one [meshlet](gpu-driven.md) at a
  time, and [virtual geometry](virtual-geometry.md) streams meshes of millions of triangles at
  the detail the frame can resolve.
- **2D rendering:** sprites, sprite sheets and animations, and an orthographic camera.
- **Terrain:** streamed heightfield tiles with splat layers, grass and trees, and ground
  queries for gameplay code.
- **[Weather and time of day](weather.md):** one deterministic, replicated state — a clock that
  turns the sun and the moon, presets that are render overrides, wind and wind zones, rain and
  snow in the air, wet ground, puddles, settling snow and footprints in it, storms with seeded
  lightning and thunder delayed by distance.
- **Particles**, **in-game UI** (text, rectangles, images), **physics** (rapier) with joints,
  motors and **ragdolls**, **audio** (kira), **input action maps**, and recording and replaying
  input.
- **Networking:** server-authoritative replication with client prediction, interpolation, RPCs
  and lag compensation, and a dedicated server.
- **Visual scripting:** graphs as a third gameplay language, beside native code or on their
  own, with a graph editor and a debugger.
- **An editor** with a viewport, gizmos, hierarchy, inspector, content browser, play-in-editor
  (networked too), terrain tools, undo/redo and a profiler.
- **AI assistants:** an [MCP server](assistants.md) through which an assistant reads and edits
  a project, builds it and runs it.
- **Shipping:** `ackee package` builds a release module, cooks the assets into one content pack
  and assembles a game folder you can zip and hand out; `ackee render` renders a replay offline
  at any resolution.

## How it fits together

Gameplay code is built into a *module* (a shared library). The engine loads it and talks to it
through a stable, versioned C ABI. The C++ SDK and the Rust SDK are thin, idiomatic layers over
that ABI. The engine and your module are built separately, with any supported compiler, and can
be swapped while the game runs.

```text
 Your game (C++ module  |  Rust module  |  graphs)
        │  C++ SDK                │  Rust SDK
        └──── stable C ABI (ackee_api.h) ────┘
 Engine (Rust): scenes · ECS · rendering · physics · audio · assets · input · networking
 Platform: winit · wgpu (DirectX 12 / Vulkan / Metal)
```

Ackee runs on **Windows**, **Linux** and **macOS** (Apple silicon), and its games on **iPhone** and
**iPad** too ([macOS, iPhone and iPad](macos.md)). The renderer has two tiers: Full, on DirectX 12, Vulkan
and Metal, and Downlevel, for WebGL2-class GPUs, which stands in cheaper techniques for the same
scenes ([GPU tiers](rendering.md#gpu-tiers)).

## About this book

The first chapters get you from a fresh checkout to a running game. The middle chapters cover
each engine feature, always with both languages side by side. The reference chapters describe
the command-line tool, the file formats and the engine's architecture.

Every sample in the repository exists in both languages, and CI checks that the C++ and Rust
versions play and render identically.
