# ADR 0015: A frame graph, two capability tiers, and preprocessed hot-reloadable WGSL

- **Status:** Accepted (the WGSL preprocessor replaced by WESL for most shaders, [ADR 0124](0124-wesl-shader-modules.md))
- **Date:** 2026-09-13
- **Supersedes:** the "grows into a render graph" wording in ADR 0003, which described a render
  graph that didn't exist.

## Context
Until now `Renderer::draw` was one function that recorded the shadow, forward,
post-processing and UI passes in a fixed order. It used textures owned directly by the
renderer. That falls short of Phase 7 in three ways:
- **More passes:** clustered light culling, cascades, GTAO, TAA and GPU particles.
- **Two very different GPU classes:** WebGPU-class devices with compute and storage buffers,
  and WebGL2-class devices without either.
- **Shared shader code:** the shaders will share lighting and skinning code, and have
  tier-specific paths.

Reloading shaders meant restarting the program.

## Decision
- **Frame graph (`ackee_render::graph`).** A `RenderGraph` is built every frame.
  - It imports long-lived textures: the output, the shadow map, the HDR target.
  - It creates transient textures from a description.
  - It adds passes that declare their reads and writes, with a closure that records into the
    command encoder.
  - `compile` checks that no pass reads a transient before a pass writes it.
  - It culls passes whose results reach no imported texture.
  - It assigns transients to pool slots, so transients with non-overlapping lifetimes share a
    texture.
  - `execute` runs the kept passes in insertion order, each in a profiler scope named after the
    pass.
  - A `TexturePool` keeps transient textures between frames and drops those unused for 60
    frames (after a resize, say).
  - The pass order is the insertion order. The data flow is validated against it, but passes
    are not reordered. That keeps frames predictable, and it kept the existing output
    byte-identical.
- **Current passes:** `shadow pass` (when shadows are on and there is geometry), `forward pass`
  (opaque and skinned meshes, sprites, particles), `post-processing`, `ui`. The depth buffer is
  the first transient.
  - *Update (Phase 7 and 12):* the graph now also carries `light cull`, `shadow cascades`,
    `spot and point shadows` (which together replaced `shadow pass`), `particle simulation`,
    `depth and motion`, `ambient occlusion`, `temporal anti-aliasing` and `debug lines`
    (`crates/ackee_render/src/renderer.rs`).
- **Tiers (`RenderCaps`, `Tier`).**
  - `Full` needs compute shaders, at least 8 storage buffers per stage with vertex storage,
    and a non-GL backend. *Update 2026-12-08: also 32 sampled textures per stage, cube map
    arrays and comparison samplers (`RenderCaps::FULL_SAMPLED_TEXTURES`,
    `FULL_DOWNLEVEL_FLAGS`).*
  - Everything else is `Downlevel`.
  - `ACKEE_RENDER_TIER=downlevel` or `Renderer::set_tier(Tier::Downlevel)` forces Downlevel
    on any GPU. Full can only be selected where it is supported.
  - On the Downlevel tier, `RenderCaps` reports compute, storage and indirect support as off,
    so features can't accidentally use them.
  - Every new rendering feature states its behaviour per tier. Today both tiers render
    identically.
- **WGSL preprocessor (`ackee_render::shader`).**
  - Directives: `#include "file"` (each file once per shader, cycles are errors), `#define`,
    `#ifdef`, `#ifndef`, `#else`, `#endif`.
  - Errors carry file and line.
  - The renderer defines `TIER_FULL` or `TIER_DOWNLEVEL`.
  - Built-in shaders are embedded with `include_str!`. `common/object.wgsl` holds the object
    and skinning code that the forward and shadow shaders share.
- **Shader hot reload.**
  - `Renderer::set_shader_sources(ShaderSources::Directory(dir))` builds from a directory. Files
    it lacks fall back to the built-in ones.
  - `poll_shader_changes` rebuilds when a file's modification time changes.
  - `reload_shaders` rebuilds every pipeline inside a wgpu validation error scope, and swaps
    them in only if preprocessing and validation succeed. Otherwise the error is logged and
    the old pipelines stay.
  - With hot reload on, the game plugin watches `ACKEE_SHADER_DIR`, or in debug builds from a
    checkout, `crates/ackee_render/src/shaders`.

## Consequences
- **Good:** the port changed no pixels. The headless test images and the C++/Rust parity
  screenshots are byte-identical to those from before it.
- **Good:** Phase 7 passes plug into the graph with declared resources, and tier-specific
  code has a single switch in both Rust and WGSL.
- **Good:** shader edits show up in a running game or the editor within half a second, and
  mistakes don't crash it.
- **Cost:** passes that share renderer state capture references in closures, so the frame
  function destructures the renderer. The graph is rebuilt every frame (a handful of small
  allocations).
- **Not yet:**
  - Buffers are not graph resources. (*Update:* ADR 0017 added *declared* resources,
    `RenderGraph::declare`, so compute passes that write buffers take part in ordering and
    culling.)
  - Culling is by visible output only.
  - The pass order is not optimized.
  - Downlevel is only exercised by forcing it on a capable GPU; a real WebGL2 run comes with the
    web player (Phase 11). (*Update:* the web player was deferred; Downlevel now also runs on
    wgpu's GL backend under Mesa llvmpipe through `scripts/downlevel-gl.sh`, which requires
    identical C++ and Rust screenshots.)
