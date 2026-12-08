<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/branding/ackee-engine-logo-dark.svg">
  <img src="docs/branding/ackee-engine-logo.svg" alt="Ackee Engine" width="400">
</picture>

A 3D and 2D game engine written in Rust, inspired by Unity and Unreal. Write gameplay code in **C++** or **Rust**, whichever you prefer.

> **Status:** Phases 0–10, 12–22, 24–27, 29–47, 50, 51 and 59–66 are done, most of them with deviations the roadmap records, and Phase 20's portrait sample is still work in progress. Phase 28 (Direct3D 12 as a first-class backend) is in progress and Phase 23 (pipelined rendering) is not finished. Phases 36–67 were planned from reviews against Unity, Unreal, Godot and Bevy and built from 2026-10-08 to 10-11, the ones planned to wait for a game among them: graphs that reach every engine call, with arrays, structs, maths, strings, timers, events and graph-made types, and a graph editor with a debugger (36–38); atomic saves, streamed music and overlaps (39); filters, occlusion, ducking, sound containers and music on the beat (40); particle curves, flipbooks, collision and trails (41); sequences and montages (42); additive scenes and streaming volumes (43); layered packs, platform services with a Steamworks shim, a relay and `ackee test` (44); behaviour trees and perception (45); vehicles (46); prefab editing, a memory profiler, a frame debugger and editor extensions (47); sky assets (50); procedural terrain (51); UI draws, rich text, localisation, accessibility and a widget kit (59); local players (60); reconnecting, host migration and voice chat (61); destruction and soft bodies (62); lens flares, vertex animation textures and game post effects (63); synths (64); full-body IK and rig nodes (65); and required components and observers (66). Built in part, with what is missing named under each milestone: water (52), regional weather (53), gameplay frameworks (54), large worlds (55), the GPU toolbelt (57), 2D (58) and crowds (67, whose agents are entities a module system can query since 2026-11-15; ten thousand walking are still over a 60 fps frame). Cheaper shadows (48) and lights at scale (56) wait for measurements on a quiet reference machine, and DLSS in every game (49) is blocked on NVIDIA's licensing (see [Phases 36–67](docs/ROADMAP.md#phases-3667-planned-2026-10-07)). **Phases 68–93** came from a comparison with Unreal Engine 5.8 and were built from 2026-10-26. Every milestone is ticked in eleven of them: text for every language (70), the asset database (73), effect graphs (76), procedural content beyond terrain (79), a UI designer (82), tools for sound designers (83), pipeline scripting and source control (84), tracing and the console (85), the gameplay systems (87), starter games (91) and the Ackee Launcher (93). Built in part, with what is missing named under each milestone: verification (68), Steam (69), the remade showcase samples (71), material graphs (74), textures and meshes for small cards (75), long views (77), level design tools (78), tools for animators (80), cinematics (81), virtual geometry everywhere (86), dedicated servers (88), the licence and how the engine is distributed (89) and WESL shaders (92). The deferred pipeline (72) and Linux and the Steam Deck (90) are not started, and Phases 94–118 are planned (101–105 merged into 100). **26, data and systems**, gave gameplay the engine's ECS in both languages: modules declare plain-data components stored in the ECS's own columns, module resources, and systems whose queries the schedule runs beside its own, in parallel pieces where a system asks, with commands, change filters, hot reload that migrates a changed layout under a running game, prediction and replication; the `swarm` sample flocks its agents that way, and at 50,000 agents the systems take 0.66 ms (1,514 fps) where the same flocking as behaviours takes 62 ms (16 fps) ([ADR 0151](docs/adr/0151-data-and-systems.md), [docs/perf.md](docs/perf.md)). **27, navigation**, bakes navigation meshes from the scene's colliders in tiles, per agent type, with links for jumps, drops, ladders, lifts and climbs, a grid for flyers, and queries from gameplay in both languages; between it and 29 the engine took the features Fogbound needed, from toon shading and gamepads to scalability presets and window modes (see [the roadmap](docs/ROADMAP.md#engine-work-for-fogbound-2026-09-24-to-10-02)). Before them, **25, raising the engine's limits**, brought skeletons of up to 65,536 joints (a palette as long as the skeleton on the Full tier, skin sections that draw a large character whole on WebGL2-class GPUs), twelve influences a vertex, a ray-traced scene and bindless texture table sized by the device (a 200,000-instance scene and 10,000 unique textures in reflections on an RTX 4070), 4,096 clustered decals, 256 fog volumes, 32 reflection probes, 64 IES profiles, and every limit the engine has in one generated [Limits](docs/book/src/limits.md) page. Before it, **24, importing assets**: FBX, OBJ and compressed glTF (meshopt, Draco, quantized, KTX2) brought in as the plain glTF the engine loads, EXR, TIFF, TGA, WebP and DDS textures with per-texture settings, folders of PBR maps that become materials, Unreal's naming conventions, generated levels of detail and colliders, an import dialog, asset inspector, preview and reimport-on-change in the editor, Poly Haven and ambientCG in a Library tab, a Blender live link, import presets for Maya, 3ds Max, ZBrush, Substance, Marmoset and Houdini, `assets.*` MCP tools and the import_gallery sample. Before it, **22, upscaling and frame generation**: a render and output resolution split at one upscaling pass, AMD's FSR 3.1 ported to WGSL (deterministic, and compared C++ against Rust like everything else), FSR 1 on WebGL2-class GPUs, NVIDIA DLSS, DLAA and Ray Reconstruction through a run-time loaded shim where NVIDIA's libraries are installed, FSR 3 and DLSS frame generation and a dynamic resolution controller in the windowed player, and the editor's Upscaling card; at 3840×2160 on an RTX 4070 the villa renders in 11.2 ms (89 fps) at FSR or DLSS Quality against 15.0 ms (67 fps) with native TAA, short of the 1.6× the roadmap asked for, and frame generation takes it from 65 to 100 frames a second presented with DLAA ([docs/perf.md](docs/perf.md)). Earlier, **21, weather and time of day**, brought a deterministic, server-replicated weather state with a clock, a solar model, rain and snow, wet ground and settling snow, volumetric clouds, storms, weather audio, keyframed light probes and the seasons sample, which in a settled storm renders at 1080p in a mean of 9.6 ms (104 fps); **19, photorealistic rendering**, a computed sky and atmosphere, volumetric fog, soft and contact shadows, area lights, subsurface scattering, a physical camera, tonemapping and grading, render volumes and `ackee render` (the villa: 5.5 ms, 182 fps, at 1080p); and **20, digital humans**, the character pipeline. **Next is Phase 100, Apple and Android** (2026-12-03): macOS, iOS, iPadOS and Android in one phase, split into Apple work and Android work, merging the former Phases 100–105 and the macOS half of Phase 11; the Web half of Phase 11 stays deferred. The scripting API is at **1.53** (587 calls): 1.53 added whether Steam Input reads a pad, a navigation link's ends and the wall clock, and 1.52 added Phase 26's data components, module resources and systems, and 1.51 gave C++, Rust and graphs in one step the 138 calls Phases 53f–91 left for it ([ADR 0125](docs/adr/0125-abi-1-51.md)): 2D skeleton events, deep snow and mud, data layers and the streaming grid, one entity's material parameters, effect channels, the IME and the system clipboard, leaderboard rows and lobby search, modules' console variables and commands, net groups, dormancy and replays, state graphs, abilities, gameplay cameras, the match and typed records, the mix desk, splines, animation curves, layers and warps, procedural volumes, spawning a prefab with its fields set, cinematics, and UI layouts read from the assets and drawn for graphs; 1.50 added DLC, and 1.49 gathered the follow-ups of Phases 40–67 (host migration, equalisers, an action's bindings, screen-reader widgets, crowds' bands, impostors) and Phase 66a's requirements. The roadmap's *Planned ABI minors* table lists what every minor from 1.2 to 1.53 added. The player also gained a performance overlay (F10), and both SDKs a shared set of easing curves, gameplay maths (`mathf`), text helpers (`strings`) and menu widgets (`widgets`). See [docs/ROADMAP.md](docs/ROADMAP.md) for every phase and what each left open.

**Documentation:** [the Ackee book](docs/book/src/SUMMARY.md) (build it with `mdbook build docs/book`, or run the *Publish the book* workflow to put it on GitHub Pages).

## Goals
- **Two gameplay languages, and a third without code.** C++ developers write normal modern C++ against the Ackee C++ SDK and never need to touch Rust. Rust developers use the Rust SDK. Both languages talk to the engine through the same stable C ABI, and both hot-reload. Visual scripts (graphs) are a third gameplay language on the same footing: a project can mix them with native code or be written in graphs alone.
- **Familiar concepts.** Actors and components, lifecycle callbacks (`on_begin_play`, `on_fixed_tick`, `on_tick`, `on_end_play`), reflected properties, functions and events that show up in the editor, prefabs, and a visual editor.
- **Batteries included.**
  - *Rendering:* PBR materials with texture maps, material files and the glTF material extensions (clearcoat, sheen, transmission, iridescence, anisotropy and more), subsurface scattering, clustered point and spot lights, rect and disc area lights, IES profiles, cascaded and local shadows with soft (PCSS) and contact shadows, image-based lighting, baked light probes, dynamic global illumination (a voxel clipmap and probes), screen-space and hardware ray-traced reflections, a physically based sky and atmosphere, volumetric fog, ambient occlusion, TAA and FXAA, decals and mesh LODs.
  - *Upscaling:* rendering below the window's size and reconstructing it with FSR 3.1 (a WGSL port, so it runs on any GPU and replays byte for byte), FSR 1 on WebGL2-class GPUs, or NVIDIA DLSS, DLAA and Ray Reconstruction when NVIDIA's libraries are installed, and FSR 3 or DLSS frame generation in the windowed player. NVIDIA Reflex paces frames for low latency on an NVIDIA GPU, through the driver's own Vulkan extension and NVAPI, with nothing to install.
  - *Cameras and post:* a physical camera (aperture, shutter, ISO, focal length), manual, physical and automatic exposure, depth of field, motion blur, HDR bloom, four tonemappers, colour grading with `.cube` lookup tables, film effects, and render volumes that blend any of it by where the camera is.
  - *Geometry at scale:* GPU-driven meshlet culling with mesh shaders where the GPU has them, and virtual geometry: meshes of millions of triangles cooked into a cluster DAG, streamed a page at a time and drawn at the detail the frame can resolve.
  - *Worlds:* streamed heightfield terrain with splat layers, grass and trees; procedural terrain from generator graphs with erosion, rivers, roads on splines, painting by rule and seeded scattering; water bodies with waves, shading, buoyancy and swimming; skies made from HDRIs with an extracted sun; weather and time of day with regional volumes, moving storms and seasons; additive scenes, sub-levels and streaming volumes; a floating origin for large worlds; impostors for distant trees, props and crowds.
  - *Effects:* GPU particles with curves, flipbooks, soft edges, collision, sub-emitters, mesh particles and trails; lens flares; vertex animation textures; and game post effects written in WGSL.
  - *2D:* sprites and sprite animation, tilemaps with autotiling and merged collider chains, 2D physics (rapier2d), 2D lights and 2D skeletons.
  - *Simulation:* physics (rapier) with joints, motors, shape casts and continuous collision detection, powered ragdolls, vehicles, destruction fractured at cook time and soft bodies, navigation meshes and crowds, input maps and input contexts with record/replay, and a multi-threaded schedule that can run gameplay components in parallel.
  - *Gameplay:* skinned glTF animation with animation graphs, montages, foot IK, full-body IK and rig nodes; sequences that key any reflected field; behaviour trees with perception and environment queries; gameplay tags, attributes and effects, data tables and smart objects; required components and observers.
  - *Audio:* kira with buses, filters, EQ, a compressor and ducking, occlusion, Doppler, sound containers, music on the beat and synth graphs rendered the same in every language.
  - *UI:* immediate-mode UI with rich text, world canvases, strings in tables with plural rules and right-to-left text, captions, colour-vision filters, screen-reader output and a widget kit in both SDKs.
  - *Networking:* server-authoritative replication with prediction, interpolation, RPCs and lag compensation, a dedicated server, reconnecting, host migration and voice chat, a relay transport, local co-op for up to four players, and networked play in the editor.
  - *Shipping:* `ackee package` with layered packs for patches, DLC and mods, platform services (achievements, stats, leaderboards, cloud saves, lobbies and Steam Input through a Steamworks shim loaded at run time), crash reports, and tests written in modules and run by `ackee test`.
  - *Tools:* the editor with a graph editor and debugger, a sequencer, a particle editor, prefab editing, a frame debugger, a memory profiler and editor extensions; a frame profiler; `ackee render` for offline capture; GPU paths for heavy cook and bake tasks, held to the CPU's results; and an MCP server (`ackee mcp`) that lets an AI assistant read and edit a project, build it and run it.
- **Two GPU tiers.** Everything above runs on the Full tier (DirectX 12, Vulkan and Metal). A Downlevel tier for WebGL2-class GPUs stands in cheaper techniques for the same scenes, and CI renders samples on it through Mesa's software rasterizer.
- **Deterministic.** The same module, scene and input recording produce the same result, down to the rendered pixels. Every sample is checked for it, C++ against Rust.
- **Modern baselines only.** C++20 or newer and Rust edition 2024 or newer (Rust 1.97.1 or newer).
- **Platforms:** Windows, Linux and macOS on Apple silicon, and games on iPhone and iPad, using wgpu (DirectX 12, Vulkan and Metal). Uploading to the App Store is not built yet.

## Play the samples

Each sample is the same game written twice, and CI checks that both versions play and render identically. The exception is Breachline, a work in progress, in Rust only so far.

![Ackee Blaster running in the editor](docs/book/src/images/blaster.png)

**Ackee Blaster** (2D): [samples/blaster_cpp](samples/blaster_cpp/src) (C++20) and [samples/blaster_rust](samples/blaster_rust/src/lib.rs) (Rust), sharing [samples/blaster_assets](samples/blaster_assets/level.ron). Sprites, particles, UI text, prefabs and seeded randomness.

**The demo** (3D): [samples/demo_cpp](samples/demo_cpp/src) and [samples/demo_rust](samples/demo_rust/src/lib.rs), sharing [samples/demo_assets](samples/demo_assets/level.ron). A character controller, physics, pickups, save/load and an animated robot. [samples/demo_graph](samples/demo_graph/graphs) is the same game in visual scripts alone, and plays identically.

**The night market** (lights): [samples/lights_cpp](samples/lights_cpp/src) and [samples/lights_rust](samples/lights_rust/src/lib.rs), sharing [samples/lights_assets](samples/lights_assets/level.ron). 480 flickering lanterns and 20 shadowed stall lamps, a night sky lighting the scene, baked light probes, ambient occlusion and TAA.

**The ragdoll playground** (physics): [samples/ragdoll_playground_cpp](samples/ragdoll_playground_cpp/src) and [samples/ragdoll_playground_rust](samples/ragdoll_playground_rust/src/lib.rs), sharing [samples/ragdoll_playground_assets](samples/ragdoll_playground_assets/level.ron). Powered ragdolls that flinch, fall and get up, a rope bridge, a motorised elevator and a bullet gallery with continuous collision detection.

**The net arena** (networking): [samples/net_arena_cpp](samples/net_arena_cpp/src) and [samples/net_arena_rust](samples/net_arena_rust/src/lib.rs), sharing [samples/net_arena_assets](samples/net_arena_assets/level.ron). Up to 16 players over the network with predicted movement, lag-compensated hitscan, a replicated score, RepNotify pickups, interpolated crates and ragdoll deaths; a C++ server takes Rust clients.

**The island** (terrain): [samples/terrain_cpp](samples/terrain_cpp/src) and [samples/terrain_rust](samples/terrain_rust/src/lib.rs), sharing [samples/terrain_assets](samples/terrain_assets/level.ron). A 2 × 2 km streamed heightfield island with four splat layers, grass and palms, footsteps chosen by the ground underfoot and boulders rolling down the hill.

**The Cornell box** (global illumination): [samples/gi_cpp](samples/gi_cpp/src) and [samples/gi_rust](samples/gi_rust/src/lib.rs), sharing [samples/gi_assets](samples/gi_assets/level.ron). Red and green walls bleeding over a white room with nothing baked, daylight through a door that gameplay opens, a sun that swings, and screen-space reflections on a polished floor.

**The showroom** (reflections): [samples/showroom_cpp](samples/showroom_cpp/src) and [samples/showroom_rust](samples/showroom_rust/src/lib.rs), sharing [samples/showroom_assets](samples/showroom_assets/level.ron). Hardware ray-traced reflections: two mirrors facing each other, a chrome sphere showing the whole hall, a walking robot and puddles that fill and drain. On a GPU without ray queries the same scene falls back to the screen-space trace.

**The warehouse** (GPU-driven rendering): [samples/warehouse_cpp](samples/warehouse_cpp/src) and [samples/warehouse_rust](samples/warehouse_rust/src/lib.rs), sharing [samples/warehouse_assets](samples/warehouse_assets/level.ron). 20,000 crates, drums and pipe bundles on 1,000 racks, culled and drawn one meshlet at a time by the GPU.

**The gallery** (virtual geometry): [samples/gallery_cpp](samples/gallery_cpp/src) and [samples/gallery_rust](samples/gallery_rust/src/lib.rs), sharing [samples/gallery_assets](samples/gallery_assets/level.ron). Sixteen statues of a quarter of a million triangles each, streamed a page at a time and drawn at whatever detail the frame can resolve.

**The villa** (photoreal rendering): [samples/villa_cpp](samples/villa_cpp/src) and [samples/villa_rust](samples/villa_rust/src/lib.rs), sharing [samples/villa_assets](samples/villa_assets/level.ron). A terrace at golden hour under a computed sky: volumetric shafts through a colonnade, soft and contact shadows, the glTF material extensions one prop at a time, a rect panel and an IES downlight indoors, a render volume across the doorway and a physical camera pulling focus.

![The villa sample](docs/book/src/images/villa.png)

**The portrait** (digital humans, work in progress): [samples/portrait_cpp](samples/portrait_cpp/src) and [samples/portrait_rust](samples/portrait_rust/src/lib.rs), sharing [samples/portrait_assets](samples/portrait_assets/level.ron). A character built in the creator from MakeHuman's CC0 library and baked into the repository: a synthesised facial performance, a look-at that keeps her eyes on the lens, a wardrobe of material variants, a stroll with foot IK, strand hair, a cloth skirt and a ragdoll knockdown. The mechanisms are all there and compared between the two languages; how she looks is still being worked on, and [docs/perf.md](docs/perf.md) lists what is wrong.

**The seasons island** (weather and time of day): [samples/seasons_cpp](samples/seasons_cpp/src) and [samples/seasons_rust](samples/seasons_rust/src/lib.rs), sharing [samples/seasons_assets](samples/seasons_assets/level.ron). A hut, a pier and a walk between them through a day that runs at sixty times: one scripted forecast -- clear, rain, storm, clearing, snow -- drives the sky, the sun and the moon turned by the clock, keyframed light probes blended across the day, the rain and the snow in the air, the wet and the white on the ground, the wind in the reeds and the lee behind the hut that the hair and the skirt drop in, seeded bolts with thunder delayed by distance, ambience beds whose volume follows the state, and footsteps chosen by what is underfoot.

**The character studio** (characters): [samples/character_cpp](samples/character_cpp/src) and [samples/character_rust](samples/character_rust/src/lib.rs), sharing [samples/character_assets](samples/character_assets/level.ron). A procedural skinned figure — body, face, hair and clothes, with baked colour, normal, roughness and occlusion maps — turning under a three-point studio rig with image-based lighting, shadows, ambient occlusion and TAA.

**Graph interop** (visual scripting): [samples/graph_interop_cpp](samples/graph_interop_cpp/src) and [samples/graph_interop_rust](samples/graph_interop_rust/src/lib.rs), sharing the door graphs in [samples/graph_interop_assets](samples/graph_interop_assets/graphs). A native keypad that graphs call and listen to, and that calls the graph back.

**More samples**, each in Rust and C++ and in `samples/parity.toml` (the [samples chapter](docs/book/src/samples.md) describes them all): **the tower** (navigation, [samples/nav_tower_rust](samples/nav_tower_rust)), **the import gallery** (asset import, [samples/import_gallery_rust](samples/import_gallery_rust)), **the hound** (a behaviour tree with perception, [samples/hound_rust](samples/hound_rust)), **the buggy** (a vehicle with a synth engine, [samples/buggy_rust](samples/buggy_rust)), **the highlands** (an 8 × 8 km valley generated from a committed graph and seed, [samples/highlands_rust](samples/highlands_rust)), **the harbour** (water, buoyancy and swimming, [samples/harbour_rust](samples/harbour_rust)), **the platformer** (tilemaps, 2D physics, 2D lights and a 2D skeleton, [samples/platformer_rust](samples/platformer_rust)), **reach** (a probe holding graph nodes to both SDKs, with a graph twin in [samples/reach_graph](samples/reach_graph)), **the sentry** (a state graph, with a graph twin in [samples/sentry_graph](samples/sentry_graph)), **fire and smoke** (an effect graph of module stacks, [samples/fire_smoke_rust](samples/fire_smoke_rust)), **the swarm** (thousands of agents as data components and systems, [samples/swarm_rust](samples/swarm_rust)), and **dissolve** and **panning water** (material graphs, [samples/dissolve_rust](samples/dissolve_rust) and [samples/panning_water_rust](samples/panning_water_rust)). The four starter templates `ackee new --template` makes projects from (`fps`, `third_person`, `top_down`, `survival`) are samples too, each in C++, Rust and graphs ([samples/starter_fps_rust](samples/starter_fps_rust) and its siblings).

![The night market sample](docs/book/src/images/night_market.png)

**Breachline** (a whole game, *work in progress*): [samples/breachline_rust](samples/breachline_rust/src/lib.rs), with [samples/breachline_assets](samples/breachline_assets/level.ron). A first-person shooter aboard a derelict freighter: five sectors of machines to clear on the way to the reactor and the Warden that runs them, three weapons, door consoles that checkpoint the game, and a HUD with a compass, shields and hit indicators. It is the one sample that is a game from its title screen to its end screen, and what it is for is everything round the shooting: a main menu with Continue, New Game and Load; a pause menu with three save slots that say what is in them; an options menu with rebindable keys, graphics settings, the upscaler and frame generation, window size and a render resolution apart from the window's, where nothing changes until Apply; and every widget answering to the mouse and the keyboard alike. It is also where the engine's graphics settings, mouse look, player settings, scene reload and mouse recordings (scripting API 1.11 to 1.13) came from.

Still open: it is in Rust only, so it is not yet in `samples/parity.toml`; the sectors past the cargo bay and the Warden fight have been built but not played through; and the level is primitives with materials on them, with no art pass.

![Breachline](docs/book/src/images/breachline.png)

**Fogbound** (a whole game, now in its own repository, [OppositeMusical/Fogbound](https://github.com/OppositeMusical/Fogbound), with the engine as a git dependency pinned to a commit). A cel-shaded first-person wave-survival game in a foggy mill town: three maps built in the editor, seven kinds of creature and a boss, twelve guns, an axe and six throwables, six wonder weapons (earned with a quest on each map or found in a Lost & Found crate, and Attuned with sparks), perks from tonic machines, a twenty-node upgrade tree, four difficulties, weather that turns from dusk to rain, storm, fog waves and snow as the waves go on, and a character creator for the player's own survivor (two bodies, five heritages with two faces each, three hair styles, twenty-four outfits, hair and cloth colours). Every model, texture, animation, icon and sound is made by its Blender scripts. It is where the engine's toon shading and ink outlines, first-person view-model materials, `load_scene` (scripting API 1.16) and the editor's `scene.set_section` and `scene.make_prefab` tools came from.

![Fogbound](docs/book/src/images/fogbound.png)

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
```bash
target/debug/ackee run samples/villa_rust
```

```bash
target/debug/ackee run samples/breachline_rust
```

Blaster: **arrows/WASD** to fly, **Space** to fire, **R** to restart. Demo: **WASD** or arrows to move, **Space** to jump, **Q/E** to orbit the camera, **F5** quick save, **F9** quick load. **Esc** quits any of them but Breachline, where it pauses and the pause menu has the way out: **WASD** and the mouse, **Space** to jump, **Shift** to sprint, **Mouse 1** to fire, **R** to reload, **E** for door consoles, **1 2 3** and **Q** for weapons, all of which its options menu can rebind. [The samples](docs/book/src/samples.md) chapter of the book covers each one.

Watch a recorded run instead of playing:
```bash
target/debug/ackee run samples/demo_rust --replay samples/demo_assets/replays/collect.ron
```

## Start from the launcher

```bash
cargo build -p ackee_cli -p ackee_player -p ackee_editor -p ackee_launcher
```
```bash
target/debug/ackee launcher
```

The Ackee Launcher lists your projects, makes new ones from the starter templates, checks your
machine for what the engine needs, plays the samples and opens the editor. Everything it does,
`ackee` does from a terminal too. See [the launcher](docs/book/src/launcher.md) in the book.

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
- **Inspector:** edits every component, including gameplay properties reflected from C++ or Rust, and a camera's physical lens with the field of view and exposure it works out to.
- **Environment:** the scene's sky, exposure, tonemapping, grading, shadows, fog, global illumination and reflections, in a panel generated from the scene format so it cannot fall behind it.
- **Terrain, graphs and ragdolls:** sculpting, painting and heightmap import; a graph editor with a debugger for visual scripts; ragdoll generation and preview.
- **Undo/redo:** Ctrl+Z / Ctrl+Y. **Save:** Ctrl+S.
- **Play:** Ctrl+P or the Play button runs the scene in the editor with the game camera and keyboard. Stop restores the scene as it was.
- **Build:** rebuilds the gameplay module; the editor hot-reloads it.
- **Networked play:** Play can start a server and up to four clients in the editor, over a simulated link.
- **Debug views:** the toolbar switches the view to one of the renderer's, among them albedo, normals, light clusters, shadow cascades, overdraw, voxels, probes and reflections.
- **Profiler:** the Profiler tab records frame times and breaks each frame down by system, component type and render pass.
- **Assistants:** `ackee edit --mcp` lets an AI assistant work in the open editor; see [AI assistants](docs/book/src/assistants.md).

## Ship a game

```bash
target/debug/ackee package samples/blaster_rust
```

This builds the gameplay module in release mode, cooks the assets into one content pack (glTF models are pre-imported, material textures are block-compressed with mips, HDR skies are pre-filtered, and scenes, prefabs, input maps and baked light probes are validated), and assembles `samples/blaster_rust/dist/blaster_rust/`: the game's executable, its module, the `.ackpak` pack and `game.toml`. Zip the folder and share it; the executable starts the game with no arguments. For shipping builds, build the tools with `--release` first. See [Cooking and packaging](docs/book/src/packaging.md).

Or render a replay offline, one PNG a frame at any resolution, with jittered sub-frames accumulated into each frame for anti-aliasing and motion blur:
```bash
target/debug/ackee render samples/villa_rust --out frames --size 3840x2160 --samples 16
```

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
| `crates/` | Engine crates: core, ECS, reflection, platform, render, assets, geometry (virtual geometry), terrain, physics, ragdolls, audio, networking, visual scripting, the scripting API and host, light baking, content packs, the asset database and importers, material, effect and point graphs, 2D, gameplay frameworks, crowds, water, the engine, the editor, the Ackee Launcher, the MCP server and the CLI |
| `sdk/rust/` | Rust SDK and proc macros |
| `sdk/cpp/` | C++20+ SDK (headers, optional `import ackee;` module, CMake package) |
| `runtime/ackee_player/` | Standalone game player |
| `runtime/ackee_server/` | Dedicated server for networked games |
| `samples/` | Samples and demos, each in both Rust and C++ (Breachline, a work in progress, is in Rust only so far; Fogbound has its own repository); `samples/parity.toml` lists the ones CI compares |
| `scripts/` | Local CI (`ci-local.sh`), the C++ compiler matrix, the Downlevel tier run, the release script, the third-party notices generator and the fetch scripts for optional SDKs (DLSS, DXC, AgilitySDK, MakeHuman) |
| `docs/` | The Ackee book (`docs/book`), architecture, roadmap, performance measurements (`perf.md`) and decision records (`adr/`) |

## Building

Requirements:
- Rust 1.97.1 or newer (installed with [rustup](https://rustup.rs)) for the engine, editor, player and SDK. On Windows, use the MSVC toolchain.
- C++ gameplay and the C++ SDK: CMake 3.28+ and one of MSVC 19.38+ (VS 2022 17.8), Clang 17+, or GCC 13+. `import ackee;` additionally needs Ninja (or VS 17.8+) and GCC 14+ on Linux.
- A GPU with Vulkan or DirectX 12. Ray-traced reflections and mesh shaders are used where the GPU has them and fall back where it does not; on DirectX 12, ray tracing needs the DXC shader compiler (`dxcompiler.dll`) beside the executable.

```bash
cargo build --workspace
cargo test --workspace
```

Run the smallest example, a spinning cube (Esc closes the window):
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

Run the checks from the CI workflow locally; logs go to `target/ci-local/`. The steps are the Rust edition guard, formatting, clippy on stable and 1.97.1, all tests on stable and 1.97.1 with GPU and C++ tests required, C++/Rust replay parity for every sample in `samples/parity.toml` (dynamic and packaged, on one thread and on many), the physics determinism hash, Miri, the book, the C++ SDK with MSVC and, through WSL, with GCC 13/14 and Clang 18, a wasm32 check of the runtime crates, and the lights, terrain and villa samples on the Downlevel tier through Mesa llvmpipe. A full run takes about two hours, so pass step names to run only some of them:
```bash
scripts/ci-local.sh
```
```bash
scripts/ci-local.sh fmt clippy test
```

## Releases
Ackee is published on two channels, as archives for Windows and Linux with the tools prebuilt: **stable**, the [latest release](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/latest), for making a game; and **nightly**, the [`nightly` pre-release](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/releases/tag/nightly), built from `main` every night it changes, for trying what is coming. [docs/RELEASING.md](docs/RELEASING.md) describes both, the version numbers and how a release is made, and [CHANGELOG.md](CHANGELOG.md) what each one changed.

## Contributing
Changes reach `main` through pull requests that pass CI and are approved by a code owner. [CONTRIBUTING.md](CONTRIBUTING.md) is the path a change takes and the terms it comes under, [docs/GOVERNANCE.md](docs/GOVERNANCE.md) who approves what, and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) how people here treat each other. Report security problems privately, as [SECURITY.md](SECURITY.md) says.

## License
The Ackee Engine is free and open source, licensed under either of

- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>), or
- the MIT License ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>),

at your option. Copyright (c) 2026 Ackee Technologies LLC. No royalties are owed for games or anything else made with it.

Some pieces are under licences of their own and are not covered by this: the Blender add-on in `tools/blender/` (GPL-3.0-or-later), the fonts and ported code listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), and the optional NVIDIA and Microsoft libraries the fetch scripts download, which come under their suppliers' terms. THIRD-PARTY-NOTICES.md says what shipping each of those asks of you.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
