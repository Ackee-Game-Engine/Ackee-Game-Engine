# Architecture

This chapter summarizes how the engine is put together. The full design notes live in
[`docs/ARCHITECTURE.md`](https://github.com/OppositeMusical/Ackee-Game-Engine/blob/main/docs/ARCHITECTURE.md),
and each major decision has an
[architecture decision record](https://github.com/OppositeMusical/Ackee-Game-Engine/tree/main/docs/adr).

## Layers

```text
 Gameplay modules (C++ | Rust)
        │ C++ SDK      │ Rust SDK
        └─ stable C ABI ┘
 ackee_script_host   loads modules, hot reload, the API implementation
 ackee_engine        App, plugins, the frame loop, the game plugin, cooking
 ackee_scene         transforms, scene and prefab formats, UI commands
 ackee_render        wgpu renderer: PBR, shadows, sprites, particles, skinning, post, UI
 ackee_physics       rapier3d        ackee_audio     kira
 ackee_asset         glTF, images, animation clips, cooked models
 ackee_vfs           content packs mounted over the disk
 ackee_ecs           archetype ECS with runtime-registered components
 ackee_reflect       property descriptions shared by both languages
 ackee_platform      winit window, input, action maps, recordings
 ackee_core          math, logging, time, handles, the profiler
```

The tools sit on top: `ackee_cli` (`ackee`), `runtime/ackee_player`, `ackee_editor_core` (the
editor's logic, without UI) and `ackee_editor` (the egui application).

## A frame

1. **Input:** window events, or the next frame of an input replay.
2. **Physics:** a fixed 60 Hz rapier step; kinematic bodies follow their transforms.
3. **Scripts:** every gameplay component's `on_tick`, grouped by type, in module order.
4. **Engine requests:** sounds, prefab spawns, save/load, status text, particle bursts.
5. **Animation and particles:** skeletal poses, sprite frames, particle simulation.
6. **Render:** shadow pass, then forward pass (meshes, skinned meshes, sprites, particles) into an
   HDR target, then bloom and tonemapping, then the UI.

Each of these steps is timed by the [profiler](../profiling.md).

## Determinism

Given the same module, scene and input recording, a game produces the same result every time:
the physics step is fixed, gameplay randomness comes from the scene's seed, and particles are
seeded per entity. The sample tests rely on this to compare C++ and Rust implementations of the
same game (and packaged against loose builds), down to identical rendered pixels.
