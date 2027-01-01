# Changelog

What changed in each release of Ackee, for people making games with it. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org) as [docs/RELEASING.md](docs/RELEASING.md) sets out.
[docs/ROADMAP.md](docs/ROADMAP.md) is the fuller record of what each phase built and why.

Every pull request a user would notice adds a line under *Unreleased*, in one of: **Added**,
**Changed**, **Fixed**, **Removed**, **Moving up** (what a project must do to move to this
version).

## [Unreleased]

Everything up to the first release: the engine as the roadmap's Phases 0–93 record it.

### Added

- Things built from parts (ABI 1.67): an `assembly` is parts from `*.part.ron` files on each other's
  places, which add up to numbers and curves. They make an engine, set up a vehicle with `dynamics`, or
  are the game's own. Parts can be swapped, tuned within bounds, worn out, held against a
  `*.limits.ron`, sampled as curves and sent as text. A `livery` paints any mesh with layered decals. See
  `samples/assembly_rust` and `samples/assembly_cpp` ([Things built from parts](docs/book/src/assemblies.md)).
- Vehicle dynamics (ABI 1.66): `dynamics` on a `vehicle` gives it tyres from a `*.tyre.ron` that warm,
  wear and share their grip, a clutch and gearbox, differentials, brakes that fade, wings, driving
  aids and harm, solved up to 1000 times a second. Physics materials and terrain layers say what they
  are like to drive on. `driving_line` finds the quickest way along a route and `driver_agent` drives
  it. `deformable` lets any entity dent and lose its parts. Vehicles without `dynamics` are as they
  were. See `samples/vehicle_dynamics_rust` and `samples/vehicle_dynamics_cpp`
  ([Dynamics](docs/book/src/vehicles.md#dynamics)).
- Large open worlds (ABI 1.65): a whole network of roads from one `*.roads.ron` file, by
  `road_network` in a scene or `road_network_load`. Its lanes are there at once; its roads,
  junctions and colliders are built near streaming sources; `road_network_line` is what a map draws.
  `[streaming] look_ahead` reads a large world ahead of a fast source. The graphics setting
  `light_fade` leaves out lights too small on the screen to matter. See `samples/road_network_rust`
  and `samples/road_network_cpp` ([A whole network from a file](docs/book/src/gameplay-api.md#a-whole-network-from-a-file)).
- Building tools and players' content (ABI 1.64): `place_cast` says where a thing would stand, on a
  grid, a snap point or along a surface, and what stands against it. `curve_sample` and
  `surface_brush` are for drawing and painting. Gates (`gate_set`, `gate` in a scene, the `Gate`
  query term) time and order the bodies that pass them, count rounds and raise `gate.Pass`.
  `content_save` keeps what players build as a package, `content_validate` and `content_use` check
  it by the game's rules before it is used, `ackee pack` makes and checks one from a folder, and
  `workshop_publish` and `workshop_subscribe` share them on Steam. See `samples/building_rust` and
  `samples/building_cpp` ([Building and sharing](docs/book/src/player-content.md)).
- Lanes and traffic (ABI 1.63): `lanes_from_road` and `lanes_join` lay lanes on roads and junctions, and
  `lane_add` and `lane_connect` lay them anywhere. Entities given to `traffic_driver_add` drive on
  them, keeping their distance, taking turns, changing lanes and finding their way; `timetable_add`
  has them call at stops. `traffic_set_physics` has vehicles near a camera driven by the physics.
  Drivers are data to query (`TrafficDriver`, `ScheduledRoute`), and lanes are kept in scenes and
  saves. See `samples/traffic_rust` and `samples/traffic_cpp`
  ([Gameplay API](docs/book/src/gameplay-api.md#lanes-and-traffic)).

- Large editable worlds (ABI 1.62): `road_build` sweeps a road of any section along a curve, with
  decks, supports and walls where the ground asks for them, and `road_junction_build` joins roads.
  `terrain_buildable` says what stands against building on a piece of ground, `terrain_level_area`
  levels it, and `terrain_import_heightmap` lays a heightmap file on the land. `overlay_set` and
  `overlay_show` colour the world by a game's own numbers. `world_set_bounds` keeps gameplay's
  changes inside an area. `[game] save_world_edits` keeps changed ground, tunnels, roads and water
  in save slots, and `follow_edits` in a scene's navigation has it follow them. See
  `samples/roads_rust` and `samples/roads_cpp`
  ([Gameplay API](docs/book/src/gameplay-api.md#roads-and-junctions)).

- Water that moves (ABI 1.61): `water_fill` pours water onto a terrain, where it finds its own
  outline, rises at the rate asked for, runs into ground dug beside it and is parted by a dam.
  `water_set_level` raises and drains any body but a river, a scene's included, and the rest
  change its look, show water pouring in, drain it away and keep the sea off ground to be dug.
  Bodies are entities systems query as `WaterBody`; what is in water wears `InWater`, and
  `water.Enter` and `water.Exit` say when that changes. An ocean with a level other than 0 is now
  drawn where its level is. See `samples/canal_rust`
  ([Gameplay API](docs/book/src/gameplay-api.md#filling-and-draining-water)).

- Tunnels (ABI 1.60): `terrain_tunnel_create` takes a path and a radius and makes a lined, solid
  tunnel wherever the path runs into a hill, with its openings cut and framed. It is an entity
  systems can query as `Tunnel`; despawning it closes the hill again. The sky does not light the
  inside, nor wet it. `terrain_cut_holes` and `terrain_fill_holes` cut the ground for a game's own
  shafts and entrances, and `terrain_set_xray` shows what is under it. See
  `samples/tunnels_rust` ([Gameplay API](docs/book/src/gameplay-api.md#holes-and-tunnels)).

- Rules declared in data (ABI 1.59): a scene's `rules_file` says which function runs when, for
  which entities and with what parameters, and a change to it needs no build. Modules offer
  functions with `#[rule_function]` and `ACKEE_RULE_FUNCTION`; a component's functions, visual
  scripts' included, can be called too. The Systems panel and MCP edit the file, each rule can be
  switched as `rules.<name>`, and `system_delta` gives a rule's function its time step. See
  `samples/data_rules_rust` ([Data and systems](docs/book/src/data-and-systems.md#rules-in-a-file)).

- Triggers (ABI 1.58): a system can run when something happened instead of every time its
  stage does: `on_event = "name"`, `on_added`, `on_changed` or `on_removed` with a component.
  `event_send` raises an event with plain data, and an `Events` parameter reads what fired the
  system. Collisions, sensors, contact forces, broken joints, clients coming and going, and
  replicated fields marked to notify are events. `samples/triggers_rust` lights a lamp when a
  ball lands ([Data and systems](docs/book/src/data-and-systems.md#triggers)).

- Engine components as query data (ABI 1.57): systems query and write `Velocity`, `PointLight`,
  `SpotLight`, `DirectionalLight` and `Camera` beside their own data, and the engine carries
  the writes to the physics and the renderer. Each engine component a query can name
  publishes a schema (`component_schema`, `component_field`). `samples/engine_data_rust` rolls
  balls by their velocity ([Data and systems](docs/book/src/data-and-systems.md#engine-components)).

- Rules (ABI 1.56): every labelled system of the schedule, the engine's and the modules', is a
  rule entity that can be switched off and on again, keeping its place in the order. A module
  system declared `replaces = "physics"` runs in place of an engine rule. `[rules] disabled` in
  `ackee.toml` starts rules off, and a scene's `rules` map switches them while it is loaded.
  The editor's Systems panel has a switch for each rule, MCP has `scene.rules` and
  `scene.set_rule`, and graphs have **Rule State** and **Set Rule Enabled**.
  `samples/rules_rust` brings its own physics
  ([Data and systems](docs/book/src/data-and-systems.md#rules)).
- Runtime terraforming (ABI 1.55): gameplay changes a terrain's ground while the game runs.
  `terrain_sculpt` raises, lowers, smooths, flattens or roughens a circle; `terrain_flatten_path`
  levels a road's bed along a path, cutting into hills and filling dips, with sloped shoulders;
  `terrain_paint` paints a splat layer. Each can clear the trees and grass it covers. Height
  queries see the change at once; drawing, colliders and foliage at the end of the frame.
  `samples/terraform_rust` lays a road over the island's hills
  ([The gameplay API](docs/book/src/gameplay-api.md#terraforming)).
- Runtime meshes (ABI 1.54): gameplay builds, updates and removes mesh geometry while the game
  runs (`create_mesh`, `update_mesh`, `destroy_mesh`), with submeshes that each wear a
  material slot, materials from a file or from a few numbers with a tiling texture
  (`material_asset`, `create_material`), and entities that wear them (`spawn_mesh`,
  `set_mesh_of`), optionally with a triangle collider. They are drawn, shadowed and culled as
  imported models are. `samples/runtime_mesh_rust` builds a curved road strip
  ([The gameplay API](docs/book/src/gameplay-api.md#runtime-meshes)).
- macOS (Apple silicon only; there is no Intel or universal build): `ackee package` on a Mac makes `<name>.app`, with an `Info.plist`, an `.icns` from
  `[package] icon`, the module in `Contents/Frameworks` and the content in
  `Contents/Resources`, signed ad hoc, or with `--sign <identity>` (and `--entitlements`) for a
  Developer ID and notarization. `[package] bundle_id` and `version` name it
  ([Packaging](docs/book/src/packaging.md#on-macos-an-app-bundle)).
- macOS: a game's saves, caches and settings go in `~/Library/Application Support` and
  `~/Library/Caches`, and the editor's menus show shortcuts as ⌘, ⇧ and ⌥.
- macOS: ⌘Q (and Quit from the Dock) closes the window as its close button does, so the editor
  asks about unsaved changes first; the Dock shows `[package] icon` while `ackee run` runs a
  game; display settings name a monitor as System Settings does ("Built-in Retina Display");
  key prompts follow the keyboard layout (`Z` at `KeyW` on AZERTY); a crash report names its
  Mach exception (`EXC_BAD_ACCESS`), and `ackee package` keeps the binaries as its symbols,
  which `--upload-symbols` sends under their Mach-O UUIDs; a Steam game's `libsteam_api.dylib` goes in
  `Contents/MacOS`; the launcher's Stop ends what a build started; the C++ SDK builds with
  Apple Clang.
- macOS: C++ modules build as `.dylib` (CMake named them `.so`, which `ackee` could not find); the
  launcher started from the Finder finds `cargo` and `cmake` (`~/.cargo/bin`,
  `/opt/homebrew/bin`), which an app's `PATH` lacks there; the editor's ⌫ deletes as Delete
  does, a pinch zooms the view and ⌥⌘-drag pans it (a trackpad has no middle button), and its
  hints say ⌘ rather than Ctrl; crash reports name the macOS version, the chip and the memory;
  `scripts/ci-local.sh` and `check-rust-editions.sh` run under macOS's bash 3.2 and BSD sed.
- The editor no longer aborts when the window has no image to draw to (common on macOS while it
  is shown or resized): the frame's UI textures are kept and its input ends, as the launcher's
  shell already did.
- Nightly and stable release channels, with prebuilt archives for Windows and Linux
  ([docs/RELEASING.md](docs/RELEASING.md)).
- `ackee --version` names the channel, commit and day of a released build.
- `ackee` from a downloaded build finds the engine in the directory above its `bin/`, without
  `ACKEE_ENGINE_ROOT`.
- ABI 1.53: `pad_steam_input(pad)` in both SDKs and as a graph node says whether Steam Input
  reads a pad, from the frame it connects, so a game can pick Steam's button prompts and leave
  that pad's bindings to Steam ([Input](docs/book/src/input.md#steam)).
- `nav_link(entity)` (ABI 1.53): a navigation link's two ends in the world, its kind, and
  whether it is switched on and joined to the navigation.
- `clock()` (ABI 1.53): the date and time, with `Clock` and `DateTime` in both SDKs. A run
  with a fixed step and a replay are given clocks that repeat.
- The `particle_density` graphics setting: a preset draws a share of every emitter's
  particles without changing the simulation; `keep_density` on an emitter keeps it whole.
  `ParticleEmitter`'s `max_particles` and `area` can be set with `set_field`.
- `Highlight`: an outline round an entity and everything under it that can show through
  walls, set by name like `Appearance` (`color`, `width`, `mode`, `fill`).
- `planar_reflection`: an entity whose plane mirrors the scene itself, for lakes, polished
  floors and mirrors (the Full tier).
- A game's window shows its `[package] icon` in the taskbar, the title bar and Alt+Tab while it
  runs, from a package and from `ackee run`, where it showed Windows' generic program icon
  ([Packaging](docs/book/src/packaging.md)).
- `[window.splash]` in `ackee.toml`: a picture, a line of text in the player's language and a
  progress bar on the window while the renderer builds its pipelines, from the moment the GPU is up until the game's first frame, so a
  slow first start no longer shows a blank window
  ([The startup splash](docs/book/src/rendering.md#the-startup-splash)).

### Changed

- Drawing is cheaper, most of all landscapes on Apple's GPUs: ground painted with one or two layers, and
  ground and foliage in a scene without toon shading, clouds, tunnels, probes or reflections, are lit
  by shorter shaders to the same picture; the sky's tables are kept while the sun stands still; FSR 3
  takes about 3 ms less at 1080p. The profiler times each render pass on a Mac, and dynamic
  resolution goes by the GPU's time there ([ADR 0163](docs/adr/0163-cheaper-drawing.md),
  [numbers](docs/perf.md)).
- The editor draws ten frames a second while nobody touches it; **Draw every frame when idle** in Editor
  Preferences turns that off.
- A headless run reads the shaders `ACKEE_SHADER_DIR` names, as a windowed one does.

- A frame with tens of thousands of placed meshes takes the processor about 40% less time
  ([perf.md](docs/perf.md)).
- The engine is open source under MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`),
  replacing the Ackee Engine License 1.0 and its royalty. The copyright holder is Ackee
  Technologies LLC.
- The repository is `Ackee-Game-Engine/Ackee-Game-Engine` on GitHub. Links to the old
  address redirect.

### Fixed

- When a floating origin moves, navigation that follows the ground no longer bakes everything again,
  and a rebuild in a scene with navigation `bounds` no longer loses the terrain under it.
- `ackee parity` finds packaged games on macOS, where a package is an app bundle.
- A game with physics no longer stops for good now and then. The physics waited for a job that the
  sleeping workers had missed; the worker pool now wakes one to take it.
- A parallel layer whose systems were out of insertion order ran some of them with another
  system's view of the world, which a debug build caught as an undeclared access.
- A transform set on a spawned prefab in the frame it was spawned now takes. It used to be
  replaced by the spawn's own transform when the prefab was attached at the end of the frame.
- macOS (Metal): lit surfaces no longer draw black. wgpu's Metal mesh shaders lose what the
  fragment stage reads, so Metal draws meshlets through the compute cull instead.
- An entity whose scale mirrors its mesh (a negative determinant, such as `(-1, 1, 1)`) draws
  as the mesh's mirror image rather than inside out: the same faces are culled, lit and
  normal-mapped, in every draw path, in ray-traced hits and in the voxel clipmap, and a
  physics triangle mesh keeps its solid side.

- Physics worlds stepped at once from several threads no longer wait for ever when there
  are as many of them as the engine has workers: steps take turns in the pool. One world
  stepped from one thread, which is every game, is unchanged. 2D physics was never affected.
