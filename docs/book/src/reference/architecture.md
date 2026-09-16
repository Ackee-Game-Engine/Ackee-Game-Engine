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
 ackee_script_host   loads modules (C++, Rust and graph), hot reload, the API implementation
 ackee_engine        App, plugins, the frame loop, the game plugin, networked play, cooking
 ackee_graph         visual scripting: graph assets, the compiler and the VM
 ackee_net           networking: transports, sessions, replication, RPCs
 ackee_ragdoll       ragdolls: bone bodies between skeletal animation and physics
 ackee_scene         transforms, scene and prefab formats, UI commands
 ackee_render        wgpu renderer: PBR, clustered lights, shadows, IBL and light probes,
                     SSAO and TAA, terrain and foliage, sprites, particles, skinning, post, UI
 ackee_physics       rapier3d        ackee_audio     kira
 ackee_terrain       heightmapped terrain tiles, splat layers and ground queries
 ackee_asset         glTF, images, animation clips, cooked models, textures, skies and
                     light probe volumes
 ackee_vfs           content packs mounted over the disk
 ackee_ecs           archetype ECS with runtime-registered components
 ackee_reflect       property descriptions shared by both languages (+ ackee_reflect_derive)
 ackee_platform      winit window, input, action maps, recordings
 ackee_core          math, logging, time, handles, the profiler
```

The tools sit on top: `ackee_cli` (`ackee`), `runtime/ackee_player`, `runtime/ackee_server`
(the dedicated server), `ackee_project` (`ackee.toml` and `game.toml`, shared by all of them),
`ackee_editor_core` (the editor's logic, without UI), `ackee_editor` (the egui application) and
`ackee_bake` (the light baker both of them use).

## A frame

A frame runs the stages of the app's schedule, then renders:

1. **Pre-update:** network messages are received, then window events, or the next frame of an
   input replay; terrain tiles stream in around cameras and the bodies that need ground.
2. **Fixed update**, once per fixed step (60 per second by default, so zero, one or several times
   a frame): networked input, then every gameplay component's `on_fixed_tick`, then the
   animators that sample on fixed steps and the ragdolls they drive, then terrain colliders,
   then a rapier physics step, then the ragdolls are read back and a server sends its
   network tick.
3. **Update:** every gameplay component's `on_tick`, grouped by type, in module order; then
   engine requests (sounds, prefab spawns, save/load, status text, particle bursts); then
   skeletal poses, sprite frames and particle simulation.
4. **Post-update:** world transforms of parented entities are recomputed; then replicated
   entities are smoothed and snapshots are sent.
5. **Render:** light culling, shadow cascades and spot and point shadows, an optional depth and
   motion pre-pass with ambient occlusion, then the forward pass (meshes, skinned meshes,
   terrain and foliage, sky, sprites, particles) into an HDR target, then TAA, bloom,
   tonemapping and FXAA, then the UI.

Engine code and games can add their own systems to any stage, and order them around the engine's
by label.

Each of these steps is timed by the [profiler](../profiling.md).

## Determinism

Given the same module, scene and input recording, a game produces the same result every time:
the physics step is fixed, gameplay randomness comes from the scene's seed, and particles are
seeded per entity. The sample tests rely on this to compare C++ and Rust implementations of the
same game (and packaged against loose builds), down to identical rendered pixels.
