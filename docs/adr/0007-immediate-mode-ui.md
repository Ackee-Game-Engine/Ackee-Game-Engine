# ADR 0007: 2D, effects and in-game UI inside the one renderer, driven through the C ABI

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
Phase 5 adds a 2D sprite renderer, particles, skeletal animation and in-game UI. Each must work the same from C++ and Rust modules (every sample exists in both languages and is compared frame by frame), render headless for tests, and fit the existing wgpu renderer, scene format and editor. The editor's own UI is egui, but egui belongs to the editor process, needs Rust 1.96, and has no stable C interface for gameplay modules.

## Decision
- **One renderer, one frame.** Sprites and particles draw in the forward pass into the HDR target, after opaque meshes, so bloom and exposure apply to them as to 3D content. A 2D game is a scene with a `camera_2d`: an orthographic camera the renderer uses when no 3D camera is active. Sprites sort by layer, then by depth.
- **Scene data first.** Sprites (with sheets and named frame animations), 2D cameras, particle emitters and animators are scene fields like meshes and lights, so the editor inspects them without gameplay code, and gameplay only steers them (`play_sprite`, `burst_particles`, `play_animation`).
- **Immediate-mode UI through the ABI.** Gameplay calls `ui_rect`, `ui_text` and `ui_image` during its update; the engine collects the commands in a `UiCanvas` and draws them in a final pass over the tonemapped image, then clears the canvas. Nothing is retained, so there are no widget handles to validate across the boundary or to restore after hot reload. Coordinates are UI units, 720 tall with the origin at the top left, so layouts don't depend on resolution.
- **Text** uses fontdue to rasterize glyphs of the embedded Hack font (a monospaced font with a permissive license) into an atlas, which makes `text_width` a pure function both SDKs implement identically.
- **Determinism:** particles draw their randomness from a generator seeded by the scene seed and the entity index, and gameplay randomness comes from a seeded engine generator exposed through the ABI (`random`), not from each language's library. The same replay therefore gives byte-identical frames in C++ and Rust.
- **ABI 1.2** appends the new functions (mouse, random, UI, particles, sprite and skeletal animation, profiling scopes) to the table; 1.0 and 1.1 modules keep working.

## Consequences
- **Good:** 2D and 3D share lighting-independent effects, post-processing, physics, prefabs, the editor and packaging; the Blaster sample needed no engine code of its own.
- **Good:** UI and effects behave identically in both languages and in headless tests.
- **Cost:** immediate-mode UI is redrawn every frame by gameplay code. That's fine for HUDs and menus, but complex interfaces (scrolling lists, text input) will need a retained layer on top later.
- **Cost:** particles simulate on the CPU, which limits emitters to thousands rather than millions of particles; GPU simulation can come later without changing the scene format. *Update 2026-12-08: the Full tier simulates particles on the GPU since Phase 7, and layout files ([ADR 0115](0115-ui-layouts.md)) are drawn as immediate-mode calls, so the UI still has no retained layer.*
