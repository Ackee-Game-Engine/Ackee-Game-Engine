# Architecture

This chapter summarizes how the engine is put together. The full design notes live in
[`docs/ARCHITECTURE.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/ARCHITECTURE.md),
and each major decision has an
[architecture decision record](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/tree/main/docs/adr).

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
 ackee_render        wgpu renderer on a frame graph, in two tiers: PBR and the glTF material
                     extensions, clustered and area lights, soft and contact shadows, IBL,
                     light probes and dynamic GI, screen-space and ray-traced reflections,
                     meshlets and virtual geometry, the atmosphere and volumetric fog, SSAO
                     and TAA, terrain and foliage, sprites, particles, skinning, the physical
                     camera, depth of field, motion blur, grading, UI; the render and output
                     sizes, and the upscale and frame generation driven between them
 ackee_upscale       FSR 3.1 and FSR 3 frame generation in WGSL, FSR 1, and DLSS through
                     ackee_streamline
 ackee_streamline    NVIDIA Streamline's C interface, loaded at run time where it is there
 ackee_physics       rapier3d        ackee_audio     kira
 ackee_terrain       heightmapped terrain tiles, splat layers and ground queries
 ackee_asset         glTF, images, animation clips, meshlets, cooked models, textures, skies,
                     light probe volumes, IES profiles and lookup tables
 ackee_geometry      virtual geometry: the cluster DAG and its `.ackgeo` pages
 ackee_vfs           content packs mounted over the disk
 ackee_ecs           archetype ECS with runtime-registered components
 ackee_reflect       property descriptions shared by both languages (+ ackee_reflect_derive)
 ackee_platform      winit window, input and touch, action maps, recordings, the device
 ackee_core          math, logging, time, handles, the profiler
```

The tools sit on top: `ackee_cli` (`ackee`), `runtime/ackee_player`, `runtime/ackee_server`
(the dedicated server), `ackee_project` (`ackee.toml` and `game.toml`, shared by all of them),
`ackee_editor_core` (the editor's logic, without UI), `ackee_editor` (the egui application),
`ackee_bake` (the light baker both of them use) and `ackee_mcp` (the
[MCP server](../assistants.md) behind `ackee mcp` and `ackee edit --mcp`).

Beside the layers sit crates for one area each, which the engine and the tools use: `ackee_anim`
(the animation runtime, IK, cloth and hair), `ackee_curve` (keyed curves), `ackee_character` (the
character creator's core), `ackee_2d` and `ackee_physics2d` (2D), `ackee_destruction`,
`ackee_crowd`, `ackee_water`, `ackee_nav` (navigation), `ackee_terragen` (procedural terrain),
`ackee_pcg` (point graphs), `ackee_material` (material graphs), `ackee_fx` (effect graphs),
`ackee_gameplay` (tags, attributes, effects and data tables), `ackee_synth` (procedural audio),
`ackee_audio_middleware` and `ackee_audio_shim` (FMOD and Wwise), `ackee_voice`,
`ackee_platform_services` and `ackee_steam` (achievements, cloud saves and Steamworks),
`ackee_report` (crash reports), `ackee_gpu_jobs` (GPU paths for the tools), `ackee_assetdb` (the
asset database) and `ackee_import` (importing from other tools, never linked into a game). The ABI
is `ackee_script_api` (the C declarations) over `ackee_abi_core` (the generated shims), and the
editor's extension ABI is `ackee_editor_api`. The Ackee Launcher is `ackee_launcher` over
`ackee_launcher_core`, drawn with `ackee_ui_kit`, which it shares with the editor. The full list,
with what each crate holds, is the crate table in `docs/ARCHITECTURE.md`.

## A frame

A frame runs the stages of the app's schedule, then renders:

1. **Pre-update:** network messages are received, then window events, or the next frame of an
   input replay; terrain tiles stream in around cameras and the bodies that need ground.
2. **Fixed update**, once per fixed step (60 per second by default, so zero, one or several times
   a frame): networked input, then every gameplay component's `on_fixed_tick`, then the
   [weather](../weather.md) — the clock, the transitions, this tick's gust and bolts, the wind
   field and the surface state of the ground — then the animators that sample on fixed steps and
   the ragdolls they drive, then terrain colliders, then a rapier physics step, then the ragdolls
   are read back, hair and cloth follow the final pose, delayed sounds and ambience are played,
   and a server sends its network tick.
3. **Update:** every gameplay component's `on_tick`, grouped by type, in module order; then
   engine requests (sounds, prefab spawns, save/load, status text, particle bursts); then
   skeletal poses, sprite frames and particle simulation.
4. **Post-update:** the lights flagged `sun` and `moon` are turned to where the clock puts their
   bodies and the hour's baked light probes are handed over; world transforms of parented
   entities are recomputed; then replicated entities are smoothed and snapshots are sent.
5. **Render:** the world is extracted into a frame packet and drawn from it, in a window by a
   render thread while the next frame is simulated (`[window] pipelined_rendering`). The render volumes
   around the camera are blended into the frame's settings; then GPU culling of meshlets and
   virtual-geometry clusters, light culling, shadow cascades and spot and point shadows, the
   voxel clipmap and probes of dynamic GI, the fog volume and the atmosphere's tables, a depth
   and motion pre-pass with reflections, ambient occlusion and contact shadows traced from it
   when something needs them, then the forward pass (meshes, skinned meshes, terrain and
   foliage, decals, sky, sprites, particles, rain or snow) into an HDR target, after the G-buffer
   and its lighting where the deferred pipeline is chosen, then TAA, subsurface
   scattering, motion blur and depth of field, then bloom, exposure, tonemapping, grading and
   FXAA, then the UI. Passes whose feature is off are not in the frame at all. With an
   [upscaler](../upscaling.md), everything up to motion blur and depth of field is drawn below
   the window's size, the upscale takes TAA's place, and bloom onwards runs at the window's size;
   in a window with frame generation on, a generated frame is presented before each real one.

Engine code and games can add their own systems to any stage, and order them around the engine's
by label. Systems that declare what they touch run beside each other on the engine's worker
pool, and component types that opt in have their entities ticked in parallel; the result is the
same as on one thread ([Threads](../threads.md)).

Each of these steps is timed by the [profiler](../profiling.md).

## Determinism

Given the same module, scene and input recording, a game produces the same result every time:
the physics step is fixed, gameplay randomness comes from the scene's seed, and particles are
seeded per entity. The sample tests rely on this to compare C++ and Rust implementations of the
same game (and packaged against loose builds, and one thread against many), down to identical
rendered pixels. The comparison is between the two languages, so it catches them disagreeing and
not both being wrong in the same way; the renderer's own tests are what check a picture against
what it should be.
